//! GZ, XZ y ZST: comprimen un solo flujo, que puede ser un archivo o un TAR.
use crate::*;
use ruzstd::decoding::BlockDecodingStrategy;
use ruzstd::decoding::FrameDecoder;
use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};

/// Ventana máxima de ZST: la mayor que se usa en la práctica (`--long=27`).
const VENTANA_ZST: u64 = 128 << 20;

/// Descomprime ZST con varios marcos seguidos y comprueba sus sumas de control.
struct Zst {
    origen: Lector,
    marco: FrameDecoder,
    abierto: bool,
    alguno: bool,
}

impl Zst {
    /// `false` al llegar al final del archivo.
    fn abrir_marco(&mut self) -> io::Result<bool> {
        loop {
            if self.origen.terminado() {
                return if self.alguno {
                    Ok(false)
                } else {
                    Err(io::ErrorKind::InvalidData.into())
                };
            }
            match self.marco.init(&mut self.origen) {
                Ok(()) => {
                    self.abierto = true;
                    self.alguno = true;
                    return Ok(true);
                }
                // Marco de anotaciones: se salta.
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                    length,
                    ..
                })) => {
                    let n = io::copy(&mut (&mut self.origen).take(length.into()), &mut io::sink())?;
                    if n != u64::from(length) {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    self.alguno = true;
                }
                Err(FrameDecoderError::WindowSizeTooBig { .. }) => {
                    return Err(io::ErrorKind::OutOfMemory.into());
                }
                Err(e) => return Err(io::Error::other(e)),
            }
        }
    }
}

impl Read for Zst {
    fn read(&mut self, destino: &mut [u8]) -> io::Result<usize> {
        if destino.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.abierto && !self.abrir_marco()? {
                return Ok(0);
            }
            while self.marco.can_collect() == 0 && !self.marco.is_finished() {
                self.marco
                    .decode_blocks(&mut self.origen, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(io::Error::other)?;
            }
            let n = self.marco.read(destino)?;
            if n > 0 {
                return Ok(n);
            }
            let anunciada = self.marco.get_checksum_from_data();
            if anunciada.is_some() && anunciada != self.marco.get_calculated_checksum() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.abierto = false;
        }
    }
}

/// Cuenta lo que se descomprime, se guarde o no, y corta si pasa del límite.
struct Medidor {
    origen: Box<dyn Read + Send>,
    leidos: u64,
    max: u64,
    salida: Arc<Salida>,
    /// Al listar se informa de los bytes; al extraer solo de que sigue vivo.
    informar: bool,
    sin_avisar: u64,
}

impl Read for Medidor {
    fn read(&mut self, destino: &mut [u8]) -> io::Result<usize> {
        let n = self.origen.read(destino)?;
        self.leidos += n as u64;
        self.sin_avisar += n as u64;
        if self.leidos > self.max {
            abortar(&self.salida, FalloExtractor::DemasiadosBytes);
        }
        if self.sin_avisar >= LATIDO_CADA {
            let bytes = if self.informar { self.sin_avisar } else { 0 };
            self.salida.decir(&Novedad::Avance { bytes });
            self.sin_avisar = 0;
        }
        Ok(n)
    }
}

/// Guarda lo descomprimido para no tener que repetirlo al extraer. Si no cabe o no se
/// puede escribir, se deja y todo sigue como si no la hubiera.
pub struct Copia {
    destino: File,
    bytes: u64,
    max: u64,
    entera: bool,
}

impl Copia {
    pub fn nueva(destino: File, max: u64) -> Self {
        Self {
            destino,
            bytes: 0,
            max,
            entera: true,
        }
    }
    fn anadir(&mut self, datos: &[u8]) {
        let total = self.bytes + datos.len() as u64;
        if self.entera && total <= self.max && self.destino.write_all(datos).is_ok() {
            self.bytes = total;
        } else {
            self.entera = false;
        }
    }
}

/// Descomprime por adelantado en otro hilo, para que leer y escribir vayan a la vez.
struct Adelanto {
    rx: Receiver<io::Result<Vec<u8>>>,
    actual: io::Cursor<Vec<u8>>,
    /// Tras un fallo no se puede seguir como si el archivo hubiera terminado.
    roto: bool,
    copia: Option<Copia>,
}

impl Adelanto {
    fn nuevo(mut origen: impl Read + Send + 'static, copia: Option<Copia>) -> Self {
        let (tx, rx) = sync_channel(16);
        std::thread::spawn(move || {
            loop {
                let mut b = vec![0; BLOQUE];
                let r = origen.read(&mut b).map(|n| {
                    b.truncate(n);
                    b
                });
                let fin = r.as_ref().map_or(true, Vec::is_empty);
                if tx.send(r).is_err() || fin {
                    break;
                }
            }
        });
        Self {
            rx,
            actual: io::Cursor::default(),
            roto: false,
            copia,
        }
    }
}

impl Read for Adelanto {
    fn read(&mut self, destino: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.actual.read(destino)?;
            if n > 0 || destino.is_empty() {
                return Ok(n);
            }
            match self.rx.recv() {
                Ok(Ok(b)) => {
                    if let Some(c) = &mut self.copia {
                        c.anadir(&b);
                    }
                    self.actual = io::Cursor::new(b);
                }
                Ok(Err(e)) => {
                    self.roto = true;
                    return Err(e);
                }
                Err(_) if self.roto => return Err(io::ErrorKind::InvalidData.into()),
                Err(_) => return Ok(0),
            }
        }
    }
}

type Flujo = io::Chain<io::Cursor<Vec<u8>>, Medidor>;

/// XZ con varios hilos, si está dividido en bloques y caben en la memoria. Cualquier duda
/// se deja al lector normal, que explica mejor los fallos.
fn xz_en_paralelo(lector: Lector) -> Option<impl Read + Send> {
    let mut x = lzma_rust2::XzReaderMt::new(lector, false, nucleos().min(16) as u32).ok()?;
    (x.limit_memory(MEMORIA_HILOS).ok()? >= 2).then_some(x)
}

/// Devuelve el contenido y si parece un TAR.
fn abrir(
    formato: Formato,
    lector: Lector,
    max: u64,
    salida: &Arc<Salida>,
    informar: bool,
) -> Resultado<(Flujo, bool)> {
    let origen: Box<dyn Read + Send> = match formato {
        Formato::Gz => Box::new(flate2::read::MultiGzDecoder::new(lector)),
        Formato::Xz => {
            let kib = (DICCIONARIO_MAX >> 10) as u32;
            match xz_en_paralelo(lector.clone()) {
                Some(x) => Box::new(x),
                None => Box::new(lzma_rust2::XzReader::new_mem_limit(lector, true, kib)),
            }
        }
        Formato::Zst => {
            let mut marco = FrameDecoder::new();
            marco.set_max_window_size(VENTANA_ZST);
            Box::new(Zst {
                origen: lector,
                marco,
                abierto: false,
                alguno: false,
            })
        }
        _ => return Err(FalloExtractor::Protocolo),
    };
    let mut m = Medidor {
        origen,
        leidos: 0,
        max,
        salida: salida.clone(),
        informar,
        sin_avisar: 0,
    };
    let mut inicio = Vec::new();
    (&mut m)
        .take(512)
        .read_to_end(&mut inicio)
        .map_err(|e| match e.kind() {
            io::ErrorKind::OutOfMemory => FalloExtractor::DemasiadaMemoria,
            _ => FalloExtractor::Danado,
        })?;
    let tar = inicio.get(257..262) == Some(b"ustar");
    Ok((io::Cursor::new(inicio).chain(m), tar))
}

pub fn listar(
    formato: Formato,
    lector: Lector,
    salida: &Arc<Salida>,
    elementos: u32,
    max: u64,
    copia: Option<Copia>,
) -> Resultado<()> {
    let (flujo, tar) = abrir(formato, lector, max, salida, true)?;
    if tar {
        let flujo = Adelanto::nuevo(flujo, copia);
        let mut resto = formato_tar::listar(formato_tar::seguido(flujo), salida, elementos)?;
        // Hay que llegar al final para comprobar la suma de control. Si falla, la lista se
        // enseña igual, y al extraer se explicará el fallo.
        if resto.copia.as_ref().is_some_and(|c| c.entera)
            && descartar(&mut resto, salida, &mut vec![0; BLOQUE]).is_ok()
            && let Some(c) = resto.copia.take()
            && c.entera
        {
            // Se cierra antes de avisar.
            drop(c.destino);
            salida.decir(&Novedad::Copiado { bytes: c.bytes });
        }
        return Ok(());
    }
    salida.anotar(
        &Novedad::Entrada(Entrada {
            nombre: String::new(),
            bytes: None,
            clase: Clase::Archivo,
            cifrado: false,
            modificado: None,
            hora_local: false,
        }),
        false,
    );
    Ok(())
}

pub fn trabajar(
    formato: Formato,
    lector: Lector,
    max: u64,
    rx: Receiver<Trabajo>,
    c: &Contador,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    let (flujo, tar) = abrir(formato, lector, max, salida, false)?;
    let mut flujo = Adelanto::nuevo(flujo, None);
    if tar {
        // La suma de control está al final: hay que llegar hasta ella. Si no cuadra, no
        // se puede saber qué archivos están mal y no se entrega ninguno.
        let mut resto = formato_tar::trabajar(formato_tar::seguido(flujo), rx, c, salida)?;
        return descartar(&mut resto, salida, &mut vec![0; BLOQUE])
            .map_err(|_| FalloExtractor::Danado);
    }
    let Ok(mut t) = rx.recv() else { return Ok(()) };
    if t.indice != 0 {
        return Err(FalloExtractor::Protocolo);
    }
    let r = copiar(&mut flujo, &mut t.destino, c, salida, &mut vec![0; BLOQUE]);
    drop(t);
    contar(salida, 0, r);
    Ok(())
}
