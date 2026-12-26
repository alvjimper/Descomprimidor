//! RAR, solo para extraer.
use crate::*;
use rars::{
    Archive, ArchiveFamily, ArchiveMember, ArchiveReadOptions, ArchiveReader, AttrSource, Error,
    ErrorKind, ExtractionDecision, ExtractionErrorAction, StoredTimestamp,
    filename::LegacyNameEncoding,
};
use std::cell::{Cell, RefCell};

fn fallo(e: &Error) -> FalloExtractor {
    match e.kind() {
        ErrorKind::PasswordRequired => FalloExtractor::Cifrado,
        ErrorKind::BadPassword => FalloExtractor::ClaveIncorrecta,
        ErrorKind::UnsupportedFormat | ErrorKind::UnsupportedFeature => {
            FalloExtractor::MetodoNoAdmitido
        }
        ErrorKind::ResourceLimit => match e.root_cause() {
            Error::HeaderCountLimitExceeded { .. } => FalloExtractor::DemasiadosElementos,
            _ => FalloExtractor::DemasiadaMemoria,
        },
        _ => FalloExtractor::Danado,
    }
}

fn opciones(clave: Option<&Secreto>, elementos: u32) -> ArchiveReadOptions<'_> {
    // Cada archivo puede llevar varias cabeceras auxiliares.
    let mut o = ArchiveReadOptions::with_optional_password(clave.map(|c| c.revelar().as_bytes()))
        .with_max_header_count(u64::from(elementos) * 4 + 64)
        .with_max_header_bytes(256 << 20)
        .with_max_rar50_dictionary_bytes(DICCIONARIO_MAX)
        .with_max_reader_workspace_bytes(DICCIONARIO_MAX + (512 << 20))
        .with_strict_member_sizes(true);
    // Los RAR antiguos pueden incluir programas propios: nunca se ejecutan.
    o.allow_rar3_vm_programs = false;
    o
}

fn abrir(lector: Lector, o: ArchiveReadOptions<'_>) -> Resultado<Archive> {
    let a = ArchiveReader::read_reader_with_options(lector, o).map_err(|e| fallo(&e))?;
    if a.is_volume() {
        return Err(FalloExtractor::VariosVolumenes);
    }
    Ok(a)
}

/// Los fragmentos de un RAR son RAR completos, que se numeran por dentro. `None` si es uno
/// solo, o un RAR cortado sin más, que se lee como si no lo estuviera.
fn abrir_partes(lector: &Lector, o: ArchiveReadOptions<'_>) -> Resultado<Option<Vec<Archive>>> {
    let partes = lector.fragmentos();
    let mut firma = [0; 6];
    let propio = |l: &Lector, f: &mut [u8]| l.leer_en(f, 0).is_ok() && f == b"Rar!\x1A\x07";
    if !partes.get(1).is_some_and(|l| propio(l, &mut firma)) {
        return Ok(None);
    }
    let partes: Resultado<Vec<Archive>> = partes
        .into_iter()
        .map(|l| {
            let a = ArchiveReader::read_reader_with_options(l, o).map_err(|e| fallo(&e))?;
            a.is_volume()
                .then_some(a)
                .ok_or(FalloExtractor::VariosVolumenes)
        })
        .collect();
    let partes = partes?;
    let entero = partes.first().and_then(Archive::is_first_volume) != Some(false)
        && partes.last().and_then(Archive::has_next_volume) != Some(true);
    entero
        .then_some(Some(partes))
        .ok_or(FalloExtractor::VariosVolumenes)
}

fn clase(m: &ArchiveMember) -> Clase {
    const ENLACE_WINDOWS: u64 = 0x400;
    let atributos = m.meta.file_attr;
    let unix = match m.meta.attr_source() {
        AttrSource::Unix => clase_unix(atributos as u32),
        AttrSource::Dos if atributos & ENLACE_WINDOWS != 0 => Some(Clase::Enlace),
        _ => None,
    };
    match unix {
        _ if m.meta.is_redirection => Clase::Enlace,
        Some(c @ (Clase::Enlace | Clase::Especial)) => c,
        _ if m.meta.is_directory => Clase::Carpeta,
        _ => Clase::Archivo,
    }
}

pub fn listar(lector: Lector, clave: Option<&Secreto>, salida: &Salida, max: u32) -> Resultado<()> {
    let o = opciones(clave, max);
    if let Some(partes) = abrir_partes(&lector, o)? {
        let letras = rars::detect_volume_legacy_name_encoding(&partes);
        let miembros = rars::volume_members(&partes).map_err(|e| fallo(&e))?;
        return anunciar(miembros.into_iter(), letras, salida, max);
    }
    let archivo = abrir(lector, o)?;
    let letras = archivo.detect_legacy_name_encoding();
    anunciar(archivo.members(), letras, salida, max)
}

fn anunciar(
    miembros: impl Iterator<Item = ArchiveMember>,
    letras: Option<LegacyNameEncoding>,
    salida: &Salida,
    max: u32,
) -> Resultado<()> {
    for (n, m) in miembros.enumerate() {
        if n >= max as usize {
            return Err(FalloExtractor::DemasiadosElementos);
        }
        let nombre = m.decoded_name(letras).map_err(|e| fallo(&e))?;
        let (modificado, hora_local) = match m.meta.stored_modification_time() {
            Some(StoredTimestamp::UnixSeconds(s)) => (Some(i64::from(s)), false),
            Some(f @ StoredTimestamp::DosLocal(_)) => (f.calendar_fields().map(segundos), true),
            _ => (None, false),
        };
        salida.anotar(
            &Novedad::Entrada(Entrada {
                nombre: recortar(String::from_utf8_lossy(&nombre).into_owned()),
                bytes: Some(m.meta.unpacked_size),
                clase: clase(&m),
                cifrado: m.meta.is_encrypted,
                modificado,
                hora_local,
            }),
            false,
        );
    }
    Ok(())
}

/// Lo que se está escribiendo. La librería tiene una copia para enviar los datos y
/// nosotros otra para cerrarlo antes de avisar.
#[derive(Clone)]
struct Destino {
    indice: u32,
    archivo: Arc<Mutex<Option<BufWriter<File>>>>,
    bytes: Arc<AtomicU64>,
    c: Arc<Contador>,
    salida: Arc<Salida>,
}

impl Destino {
    fn nuevo(t: Trabajo, c: &Arc<Contador>, salida: &Arc<Salida>) -> Self {
        Self {
            indice: t.indice,
            archivo: Arc::new(Mutex::new(Some(BufWriter::with_capacity(
                BLOQUE, t.destino,
            )))),
            bytes: Arc::default(),
            c: c.clone(),
            salida: salida.clone(),
        }
    }
    fn soltar(&self) -> Option<BufWriter<File>> {
        self.archivo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
    /// Termina de escribir y avisa.
    fn cerrar(&self, cierres: &Cierres) {
        let Some(a) = self.soltar() else { return };
        let (destino, datos) = a.into_parts();
        let Ok(datos) = datos else {
            abortar(&self.salida, FalloExtractor::Escritura)
        };
        let indice = self.indice;
        let bytes = self.bytes.load(Ordering::Relaxed);
        cierres.cerrar(Trabajo { indice, destino }, datos, bytes);
    }
}

impl Write for Destino {
    fn write(&mut self, datos: &[u8]) -> io::Result<usize> {
        let n = datos.len() as u64;
        if let Err(f) = self.c.sumar(n) {
            abortar(&self.salida, f);
        }
        let mut a = self.archivo.lock().unwrap_or_else(PoisonError::into_inner);
        if a.as_mut().is_none_or(|a| a.write_all(datos).is_err()) {
            abortar(&self.salida, FalloExtractor::Escritura);
        }
        let antes = self.bytes.fetch_add(n, Ordering::Relaxed);
        // Un aviso cada vez que se cruza un múltiplo.
        let bytes = ((antes + n) / AVISAR_CADA - antes / AVISAR_CADA) * AVISAR_CADA;
        if bytes > 0 {
            self.salida.decir(&Novedad::Avance { bytes });
        }
        Ok(datos.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Descarta datos avisando de que sigue vivo.
struct Nada(Arc<Salida>, u64);
impl Write for Nada {
    fn write(&mut self, datos: &[u8]) -> io::Result<usize> {
        self.1 += datos.len() as u64;
        if self.1 >= LATIDO_CADA {
            self.1 = 0;
            self.0.decir(&Novedad::Avance { bytes: 0 });
        }
        Ok(datos.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Marcha {
    siguiente: u32,
    /// Pedido que aún no ha llegado.
    pendiente: Option<Trabajo>,
    /// El que se está extrayendo.
    actual: Option<Destino>,
}

pub fn trabajar(
    lector: Lector,
    clave: Option<&Secreto>,
    elementos: u32,
    rx: Receiver<Trabajo>,
    c: &Arc<Contador>,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    let o = opciones(clave, elementos);
    if let Some(partes) = abrir_partes(&lector, o)? {
        return trabajar_partes(&partes, o, rx, c, salida);
    }
    let archivo = abrir(lector, o)?;
    let cierres = Cierres::nuevos(salida);
    // En un RAR «sólido» cada archivo necesita los anteriores: no se pueden saltar.
    let solido = archivo.has_solid_flag() || archivo.members().any(|m| m.is_solid());
    let anunciar = |indice, r| {
        if !contar(salida, indice, r) {
            salir(1);
        }
    };
    let marcha = RefCell::new(Marcha {
        siguiente: 0,
        pendiente: rx.recv().ok(),
        actual: None,
    });
    // Los RAR antiguos no comprueban la clave: si es mala, parece dañado.
    let segun_clave = |m: &ArchiveMember, e: &Error| match fallo(e) {
        FalloExtractor::Danado
            if m.meta.is_encrypted && m.meta.family != ArchiveFamily::Rar50Plus =>
        {
            FalloExtractor::ClaveIncorrecta
        }
        f => f,
    };
    let ultimo = RefCell::new(None::<ArchiveMember>);

    let r = archivo.extract_with_control_and_errors(
        o,
        |m| {
            let mut s = marcha.borrow_mut();
            if let Some(d) = s.actual.take() {
                d.cerrar(&cierres);
            }
            let este = s.siguiente;
            s.siguiente += 1;
            if s.pendiente.is_none() {
                return Ok(ExtractionDecision::Stop);
            }
            let Some(t) = s.pendiente.take_if(|t| t.indice == este) else {
                return Ok(if solido && m.meta.has_payload() {
                    ExtractionDecision::Extract(Box::new(Nada(salida.clone(), 0)))
                } else {
                    ExtractionDecision::Skip
                });
            };
            let d = Destino::nuevo(t, c, salida);
            s.actual = Some(d.clone());
            // Puede esperar: el principal enviará otro o cerrará la lista.
            s.pendiente = rx.recv().ok();
            *ultimo.borrow_mut() = Some(m.clone());
            Ok(ExtractionDecision::Extract(Box::new(d)))
        },
        |m, e| {
            if let Some(d) = marcha.borrow_mut().actual.take() {
                drop(d.soltar());
                anunciar(d.indice, Err(segun_clave(m, e)));
            }
            Ok(ExtractionErrorAction::Continue)
        },
    );

    let mut s = marcha.into_inner();
    let resto = match r {
        Ok(_) => {
            if let Some(d) = s.actual.take() {
                d.cerrar(&cierres);
            }
            FalloExtractor::Danado
        }
        Err(e) => {
            let f = ultimo
                .borrow()
                .as_ref()
                .map_or_else(|| fallo(&e), |m| segun_clave(m, &e));
            if let Some(d) = s.actual.take() {
                drop(d.soltar());
                anunciar(d.indice, Err(f));
            }
            f
        }
    };
    // Lo que no se llegó a leer.
    for t in s.pendiente.take().into_iter().chain(rx) {
        let indice = t.indice;
        drop(t);
        anunciar(indice, Err(resto));
    }
    cierres.terminar();
    Ok(())
}

/// Como `trabajar`, con un RAR en varias partes. Un archivo puede empezar en una y acabar en
/// otra, así que se leen todas seguidas y se descarta lo que no se ha pedido.
fn trabajar_partes(
    partes: &[Archive],
    o: ArchiveReadOptions<'_>,
    rx: Receiver<Trabajo>,
    c: &Arc<Contador>,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    let cifrados: Vec<bool> = rars::volume_members(partes)
        .map_err(|e| fallo(&e))?
        .iter()
        .map(|m| m.meta.is_encrypted && m.meta.family != ArchiveFamily::Rar50Plus)
        .collect();
    let cierres = Cierres::nuevos(salida);
    let mut pendiente = rx.recv().ok();
    let mut actual: Option<Destino> = None;
    // Aquí la librería no dice cuál es: los da en el orden de la lista, enlaces incluidos.
    let siguiente = Cell::new(0);
    let r = rars::extract_volumes_with_links(
        partes,
        o,
        |_| -> rars::Result<Box<dyn Write>> {
            let este = siguiente.replace(siguiente.get() + 1);
            // La librería pide el siguiente cuando ha comprobado el anterior.
            if let Some(d) = actual.take() {
                d.cerrar(&cierres);
            }
            if pendiente.is_none() {
                return Err(Error::Cancelled);
            }
            let Some(t) = pendiente.take_if(|t| t.indice as usize == este) else {
                return Ok(Box::new(Nada(salida.clone(), 0)));
            };
            let d = Destino::nuevo(t, c, salida);
            actual = Some(d.clone());
            pendiente = rx.recv().ok();
            Ok(Box::new(d))
        },
        |_, _| {
            siguiente.set(siguiente.get() + 1);
            Ok(())
        },
    );
    let mut resto = match &r {
        Ok(()) => FalloExtractor::Danado,
        Err(e) => fallo(e),
    };
    if let Some(d) = actual.take() {
        if r.is_ok() {
            d.cerrar(&cierres);
        } else {
            // Los RAR antiguos no comprueban la clave: si es mala, parece dañado.
            if resto == FalloExtractor::Danado && cifrados.get(d.indice as usize) == Some(&true) {
                resto = FalloExtractor::ClaveIncorrecta;
            }
            drop(d.soltar());
            if !contar(salida, d.indice, Err(resto)) {
                salir(1);
            }
        }
    }
    for t in pendiente.into_iter().chain(rx) {
        let indice = t.indice;
        drop(t);
        if !contar(salida, indice, Err(resto)) {
            salir(1);
        }
    }
    cierres.terminar();
    Ok(())
}
