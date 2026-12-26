//! Carpeta segura: lo extraído queda con nombres al azar, sin extensión y sin permiso
//! de ejecución. Los nombres originales solo están en el índice.
use crate::destino::Temporal;
use crate::extraer::Pieza;
use crate::paralelo::repartir;
use crate::{
    Apertura, Comprimido, Contexto, ErrorOp, FalloExtractor, Informe, Opciones, Progreso,
    Resultado, Secreto, Vista, sistema,
};
use politica::{Aviso, Bloqueo, CABECERA, Limites, Tipo, confirmar, por_contenido, por_nombre};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const INDICE_MAX: usize = 256 << 20;
/// Con esto empezaría un índice de otro formato. El de ahora empieza por su longitud, que
/// nunca llega a tanto.
const OTRO_FORMATO: [u8; 4] = *b"DSG\xFF";
/// Lo que se espera a que otro programa suelte el índice.
const PACIENCIA: Duration = Duration::from_secs(2);
const FILE_SHARE_READ: u32 = 1;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub const AVISO_EXPORTAR: &str = "Fuera de la app este archivo deja de estar protegido: \
se abrirá con otros programas y podría aprovechar un fallo en ellos.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guardado {
    /// Nombre real en el disco: 32 cifras hexadecimales al azar.
    id: String,
    /// Ruta original. Para enseñarla, usar `politica::visible`.
    pub partes: Vec<String>,
    /// Comprimido del que salió.
    pub origen: String,
    pub tipo: Tipo,
    pub bytes: u64,
    /// Cuántos comprimidos había que abrir para llegar a él.
    pub nivel: u8,
    pub modificado: Option<SystemTime>,
}
impl Guardado {
    pub fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Default)]
pub struct InformeSeguro {
    /// Identificadores de lo guardado.
    pub guardados: Vec<String>,
    pub bloqueados: Vec<(usize, Bloqueo)>,
    pub danados: Vec<(usize, FalloExtractor)>,
    pub bytes: u64,
    pub sin_marca: bool,
    pub tiempo: Duration,
}

pub struct Boveda {
    raiz: PathBuf,
    elementos: Vec<Guardado>,
    /// Vaciarla al cerrar la app.
    pub vaciar_al_cerrar: bool,
    /// Archivos que se han conservado sin su nombre, porque el índice estaba estropeado.
    pub recuperados: usize,
    _cerrojo: File,
}

enum Lectura {
    Bien(Vec<Guardado>),
    Falta,
    Estropeado,
}

/// Solo se da por estropeado lo que se ha podido leer y no tiene sentido. Si no se puede
/// leer, es un error: quien llama no debe borrar nada.
fn leer_lista(ruta: &Path) -> Resultado<Lectura> {
    let leer = || -> io::Result<Option<Vec<Guardado>>> {
        let mut f = File::open(ruta)?;
        let mut inicio = [0; 4];
        f.read_exact(&mut inicio)?;
        if inicio == OTRO_FORMATO {
            return Ok(None);
        }
        f.rewind()?;
        protocolo::recibir_hasta(&mut f, INDICE_MAX).map(Some)
    };
    let inicio = Instant::now();
    loop {
        match leer() {
            Ok(Some(v)) => return Ok(Lectura::Bien(v)),
            Ok(None) => return Err(ErrorOp::BovedaNueva),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Lectura::Falta),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                )
                // Error de comprobación, de dispositivo o de archivo dañado: el disco falla.
                || matches!(e.raw_os_error(), Some(23 | 1117 | 1392)) =>
            {
                return Ok(Lectura::Estropeado);
            }
            Err(e) if inicio.elapsed() > PACIENCIA => {
                return Err(ErrorOp::Io(
                    "no se puede leer su índice, quizá porque lo usa otro programa; \
                     no se ha tocado nada, cierra la app y vuelve a abrirla",
                    e,
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn es_id(n: &str) -> bool {
    n.len() == 32 && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn azar() -> String {
    // `RandomState` toma su semilla del generador de Windows. El nombre solo debe ser
    // imprevisible y no repetirse; la protección la dan los permisos.
    let n = || RandomState::new().hash_one(0u8);
    format!("{:016x}{:016x}", n(), n())
}

fn cabecera(archivo: &mut File) -> io::Result<Vec<u8>> {
    let mut c = Vec::new();
    archivo.rewind()?;
    archivo.take(CABECERA as u64).read_to_end(&mut c)?;
    archivo.rewind()?;
    Ok(c)
}

impl Boveda {
    /// En los datos locales del usuario.
    pub fn sitio() -> Option<PathBuf> {
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        base.is_absolute()
            .then(|| base.join("Descomprimidor").join("segura"))
    }

    pub fn abrir(raiz: &Path) -> Resultado<Self> {
        sistema::exigir_local(raiz)?;
        fs::create_dir_all(raiz).en("crear la carpeta segura")?;
        let m = fs::symlink_metadata(raiz).en("abrir la carpeta segura")?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(ErrorOp::EnlaceEnDestino(raiz.to_owned()));
        }
        let raiz = raiz.canonicalize().en("abrir la carpeta segura")?;
        // Si no se puede proteger, no se usa.
        sistema::proteger_sin_ejecucion(&raiz).en("proteger la carpeta segura")?;
        // Los archivos nuevos heredan esto de la carpeta.
        let _ = sistema::no_indexar(&raiz);
        let cerrojo = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(raiz.join("en-uso"))
            .map_err(|e| match e.raw_os_error() {
                Some(32) => ErrorOp::BovedaEnUso,
                _ => ErrorOp::Io("abrir la carpeta segura", e),
            })?;
        let mut b = Self {
            raiz,
            elementos: Vec::new(),
            vaciar_al_cerrar: false,
            recuperados: 0,
            _cerrojo: cerrojo,
        };
        b.cargar()?;
        Ok(b)
    }

    pub fn elementos(&self) -> &[Guardado] {
        &self.elementos
    }

    /// Lee el índice y pone orden. Solo se borra lo que sobra si el índice y su copia
    /// coinciden; ante la duda, se conserva.
    fn cargar(&mut self) -> Resultado<()> {
        let indice = leer_lista(&self.raiz.join("indice"))?;
        let copia = leer_lista(&self.raiz.join("indice.copia"))?;
        let (lista, seguro, guardar) = match (indice, copia) {
            (Lectura::Bien(a), Lectura::Bien(b)) => {
                let iguales = a == b;
                (a, iguales, !iguales)
            }
            // Así lo dejaban las versiones sin copia, y así queda si se corta al vaciar.
            (Lectura::Bien(a), Lectura::Falta) => (a, true, true),
            (Lectura::Bien(a), Lectura::Estropeado) | (_, Lectura::Bien(a)) => (a, false, true),
            _ => (Vec::new(), false, true),
        };
        let antes = lista.len();
        self.elementos = lista;
        let raiz = &self.raiz;
        self.elementos.retain(|g| {
            es_id(&g.id)
                && match fs::symlink_metadata(raiz.join(&g.id)) {
                    Ok(m) => m.is_file(),
                    // Si solo falla la consulta, el archivo sigue ahí.
                    Err(e) => e.kind() != io::ErrorKind::NotFound,
                }
        });
        if !seguro {
            self.recuperar()?;
        }
        if guardar || self.elementos.len() != antes {
            self.guardar_indice()?;
        }
        self.limpiar()
    }

    /// Conserva los archivos que no figuran en el índice. Se ha perdido su nombre, así que
    /// el tipo se decide por el contenido; lo irreconocible queda en la lista, bloqueado.
    fn recuperar(&mut self) -> Resultado<()> {
        let conocidos: HashSet<String> = self.elementos.iter().map(|g| g.id.clone()).collect();
        for e in fs::read_dir(&self.raiz).en("revisar la carpeta segura")? {
            let e = e.en("revisar la carpeta segura")?;
            let id = e.file_name().to_string_lossy().into_owned();
            let normal = e.file_type().is_ok_and(|t| t.is_file());
            if !es_id(&id) || !normal || conocidos.contains(&id) {
                continue;
            }
            let m = fs::metadata(e.path()).en("revisar la carpeta segura")?;
            let tipo = File::open(e.path())
                .and_then(|mut f| cabecera(&mut f))
                .ok()
                .and_then(|c| por_contenido(&c));
            self.recuperados += 1;
            let extension = match tipo {
                Some(Tipo::Pdf) => ".pdf",
                Some(Tipo::Jpg) => ".jpg",
                Some(Tipo::Png) => ".png",
                Some(Tipo::Gif) => ".gif",
                Some(Tipo::Webp) => ".webp",
                Some(Tipo::Bmp) => ".bmp",
                Some(Tipo::Texto) => ".txt",
                Some(Tipo::Mp4) => ".mp4",
                Some(Tipo::Matroska) => ".mkv",
                Some(Tipo::Mp3) => ".mp3",
                Some(Tipo::Wav) => ".wav",
                Some(Tipo::Flac) => ".flac",
                Some(Tipo::Comprimido) => " (comprimido)",
                Some(Tipo::Avi) => ".avi",
                Some(Tipo::Asf) => ".wmv",
                Some(Tipo::Mpeg) => ".mpg",
                Some(Tipo::Ts) => ".ts",
                Some(Tipo::Ogg) => ".ogg",
                Some(Tipo::Aac) => ".aac",
                Some(Tipo::Tiff) => ".tif",
                Some(Tipo::Ico) => ".ico",
                Some(Tipo::Pnm) => ".pnm",
                Some(Tipo::Dds) => ".dds",
                Some(Tipo::Heif) => ".heic",
                Some(Tipo::Jxl) => ".jxl",
                Some(Tipo::Raw) => ".dng",
                None => "",
            };
            self.elementos.push(Guardado {
                id,
                partes: vec![format!("recuperado {}{extension}", self.recuperados)],
                origen: "un índice estropeado".into(),
                tipo: tipo.unwrap_or(Tipo::Texto),
                bytes: m.len(),
                nivel: 0,
                modificado: m.modified().ok(),
            });
        }
        Ok(())
    }

    fn guardar_indice(&self) -> Resultado<()> {
        let nuevo = self.raiz.join("indice.nuevo");
        let escribir = || -> io::Result<()> {
            let mut f = File::create(&nuevo)?;
            protocolo::escribir(&mut f, &self.elementos, INDICE_MAX)?;
            f.flush()?;
            f.sync_all()?;
            drop(f);
            fs::rename(&nuevo, self.raiz.join("indice"))
        };
        escribir().en("guardar el índice de la carpeta segura")?;
        // Sin copia se sigue funcionando; con una atrasada, al abrir se nota la diferencia.
        let copia = self.raiz.join("indice.copia");
        if fs::copy(self.raiz.join("indice"), &nuevo)
            .and_then(|_| fs::rename(&nuevo, &copia))
            .is_err()
        {
            let _ = fs::remove_file(copia);
        }
        Ok(())
    }

    /// Borra lo que no esté en el índice, por ejemplo tras un corte de luz. Solo debe llamarse
    /// cuando el índice es de fiar.
    fn limpiar(&self) -> Resultado<()> {
        let conocidos: HashSet<&str> = self.elementos.iter().map(|g| g.id.as_str()).collect();
        for e in fs::read_dir(&self.raiz).en("revisar la carpeta segura")? {
            let e = e.en("revisar la carpeta segura")?;
            let nombre = e.file_name().to_string_lossy().into_owned();
            let nuestro = nombre.starts_with(".descompresor-") || es_id(&nombre);
            if nuestro && !conocidos.contains(nombre.as_str()) {
                let carpeta = e.file_type().is_ok_and(|t| t.is_dir());
                let _ = if carpeta {
                    fs::remove_dir_all(e.path())
                } else {
                    fs::remove_file(e.path())
                };
            }
        }
        Ok(())
    }

    fn buscar(&self, id: &str) -> Resultado<&Guardado> {
        self.elementos
            .iter()
            .find(|g| g.id == id)
            .ok_or(ErrorOp::NoEsta)
    }

    /// Abre un archivo guardado y vuelve a comprobar que es lo que dice.
    fn abrir_archivo(&self, g: &Guardado) -> Resultado<File> {
        let mut a = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.raiz.join(&g.id))
            .en("abrir un archivo de la carpeta segura")?;
        if !sistema::es_archivo_normal(&a, g.bytes).en("comprobar un archivo")? {
            return Err(ErrorOp::ResultadoSospechoso);
        }
        let c = cabecera(&mut a).en("comprobar un archivo")?;
        confirmar(g.tipo, &c).map_err(ErrorOp::Bloqueado)?;
        Ok(a)
    }

    /// Lo abre en un visor aislado, exclusivo para él.
    pub fn ver(&self, id: &str, clave: Option<Secreto>) -> Resultado<Vista> {
        let g = self.buscar(id)?;
        let a = self.abrir_archivo(g)?;
        Vista::abrir(&a, g.tipo, clave).map_err(ErrorOp::Visor)
    }

    /// Abre un comprimido que estaba dentro de otro.
    pub fn abrir_comprimido(
        &self,
        id: &str,
        limites: Limites,
        clave: Option<Secreto>,
        cancelar: Option<&AtomicBool>,
    ) -> Resultado<Comprimido> {
        let g = self.buscar(id)?;
        if g.tipo != Tipo::Comprimido {
            return Err(ErrorOp::FormatoDesconocido);
        }
        drop(self.abrir_archivo(g)?);
        Comprimido::abrir(
            &self.raiz.join(&g.id),
            Apertura {
                limites,
                nivel: g.nivel.saturating_add(1),
                clave,
                cancelar,
                nombre: g.partes.last().map(String::as_str),
            },
        )
    }

    /// Saca una copia a una carpeta normal. Nunca reemplaza un archivo existente.
    pub fn exportar(&self, id: &str, destino: &Path, confirmado: bool) -> Resultado<()> {
        let g = self.buscar(id)?;
        if !confirmado {
            return Err(ErrorOp::ConfirmarExportacion);
        }
        sistema::exigir_local(destino)?;
        let abierto = self.abrir_archivo(g)?;
        if fs::symlink_metadata(destino).is_ok() {
            return Err(ErrorOp::YaExisten(vec![destino.to_owned()]));
        }
        let carpeta = destino
            .parent()
            .filter(|p| p.is_dir())
            .ok_or_else(|| ErrorOp::DestinoOcupado(destino.to_owned()))?;
        let libre = sistema::espacio_libre(carpeta).en("medir el espacio libre")?;
        if g.bytes > libre {
            return Err(ErrorOp::SinEspacio);
        }
        let temporal = Temporal::nueva(carpeta)?;
        let copia = temporal.pieza(0);
        // Conserva la marca de Internet y la fecha, y toma los permisos del destino.
        let n = fs::copy(self.raiz.join(&g.id), &copia).en("copiar el archivo")?;
        drop(abierto);
        if n != g.bytes {
            return Err(ErrorOp::ResultadoSospechoso);
        }
        sistema::mover_sin_reemplazar(&copia, destino).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                ErrorOp::YaExisten(vec![destino.to_owned()])
            } else {
                ErrorOp::Io("colocar el archivo", e)
            }
        })?;
        sistema::heredar_permisos(destino).en("ajustar los permisos")
    }

    /// Borra todo. Es un borrado normal: no impide recuperar datos con herramientas especiales.
    pub fn vaciar(&mut self) -> Resultado<()> {
        self.elementos.clear();
        self.recuperados = 0;
        // Primero la copia: si se corta aquí, al volver a abrir no reaparece lo borrado.
        match fs::remove_file(self.raiz.join("indice.copia")) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(ErrorOp::Io("vaciar la carpeta segura", e));
            }
            _ => {}
        }
        self.guardar_indice()?;
        // Un visor recién cerrado puede tardar un instante en soltar su archivo.
        let limite = Instant::now() + Duration::from_secs(2);
        let quedan = loop {
            self.limpiar()?;
            let quedan = fs::read_dir(&self.raiz)
                .en("revisar la carpeta segura")?
                .flatten()
                .any(|e| es_id(&e.file_name().to_string_lossy()));
            if !quedan || Instant::now() > limite {
                break quedan;
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        if quedan {
            return Err(ErrorOp::Io(
                "vaciar la carpeta segura",
                io::Error::other("algún archivo sigue abierto; ciérralo y repite"),
            ));
        }
        Ok(())
    }
}

impl Drop for Boveda {
    fn drop(&mut self) {
        if self.vaciar_al_cerrar {
            let _ = self.vaciar();
        }
    }
}

impl Comprimido {
    /// Lo que se sabe de un elemento antes de extraerlo a la carpeta segura.
    pub fn permitido(&self, indice: usize) -> Result<Tipo, Bloqueo> {
        let e = &self.elementos[indice];
        match &e.ruta {
            Err(m) => Err(Bloqueo::Ruta(*m)),
            Ok(r) => por_nombre(r, &e.avisos),
        }
    }

    /// Extrae a la carpeta segura solo lo que se puede ver. Se ignoran `conflicto` y
    /// `aceptar_avisos`: aquí lo dudoso se bloquea siempre.
    pub fn guardar(&self, boveda: &mut Boveda, mut op: Opciones) -> Resultado<InformeSeguro> {
        let inicio = Instant::now();
        let mut informe = InformeSeguro::default();
        let (mut piezas, mut tipos, mut ids) = (Vec::new(), Vec::new(), Vec::new());
        let mut cifrados = false;
        for (i, e) in self.elementos.iter().enumerate() {
            let carpeta_limpia = e.carpeta && e.ruta.is_ok() && !e.avisos.iter().any(oculta);
            if carpeta_limpia || op.seleccion.as_ref().is_some_and(|s| !s.contains(&i)) {
                continue;
            }
            match (self.permitido(i), &e.ruta) {
                (Ok(t), Ok(r)) => {
                    cifrados |= e.cifrado;
                    tipos.push(t);

                    let id = azar();
                    piezas.push(Pieza {
                        fijo: Some(boveda.raiz.join(&id)),
                        indice: i,
                        partes: r.clone(),
                        reemplazar: false,
                        bytes: None,
                        en_arbol: false,
                    });
                    ids.push(id);
                }
                (Err(b), _) => informe.bloqueados.push((i, b)),
                (_, Err(m)) => informe.bloqueados.push((i, Bloqueo::Ruta(*m))),
            }
        }
        if cifrados && self.clave.is_none() {
            return Err(ErrorOp::NecesitaClave);
        }
        if piezas.is_empty() {
            return Ok(informe);
        }
        let (maximo, total) = self.presupuesto(&boveda.raiz, &piezas)?;
        // Se escriben ya con su nombre al azar, para no moverlos uno a uno. No cuentan hasta
        // estar en el índice; si algo falla o se corta, se borran aquí o al volver a abrir.
        let mut sin_aceptar = SinAceptar {
            raiz: boveda.raiz.clone(),
            ids: ids.iter().cloned().collect(),
        };
        let temporal = Temporal::nueva(&boveda.raiz)?;
        let mut parcial = Informe::default();
        self.vigilar(
            &temporal,
            &mut piezas,
            maximo,
            total,
            inicio,
            &mut op,
            &mut parcial,
        )?;

        // El extractor ya no existe. Se mira el contenido real antes de aceptar nada.
        let cabeceras = repartir(piezas.len(), op.cancelar, |n| {
            let p = &piezas[n];
            let Some(bytes) = p.bytes else {
                return Ok(Some(Vec::new()));
            };
            let ruta = p.sitio(&temporal);
            let mirar = || {
                self.rematar(&ruta, p.indice, bytes)?;
                File::open(&ruta)
                    .and_then(|mut f| cabecera(&mut f))
                    .en("comprobar un archivo")
            };
            match mirar() {
                // Solo se descarta ese: los demás no tienen la culpa.
                Err(ErrorOp::Io(_, e)) if es_del_antivirus(&e) => Ok(None),
                r => r.map(Some),
            }
        })?;
        let mut nuevos: Vec<Guardado> = Vec::new();
        for (((p, tipo), c), id) in piezas.into_iter().zip(tipos).zip(cabeceras).zip(ids) {
            let Some(bytes) = p.bytes else { continue };
            if op.cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorOp::Cancelado);
            }
            let revisado = c.map_or(Err(Bloqueo::Antivirus), |c| confirmar(tipo, &c));
            if let Err(b) = revisado {
                informe.bloqueados.push((p.indice, b));
                continue;
            }
            nuevos.push(Guardado {
                id,
                partes: p.partes,
                origen: self.nombre.clone(),
                tipo,
                bytes,
                nivel: self.nivel,
                modificado: self.elementos[p.indice].modificado,
            });
            informe.bytes += bytes;
        }
        let antes = boveda.elementos.len();
        informe.guardados = nuevos.iter().map(|g| g.id.clone()).collect();
        boveda.elementos.extend(nuevos);
        if let Err(e) = boveda.guardar_indice() {
            boveda.elementos.truncate(antes);
            return Err(e);
        }
        for id in &informe.guardados {
            sin_aceptar.ids.remove(id);
        }
        drop(sin_aceptar);
        if let Some(f) = op.progreso.as_mut() {
            f(Progreso {
                bytes: informe.bytes,
                total: Some(informe.bytes),
                archivos: informe.guardados.len(),
                de: informe.guardados.len(),
                transcurrido: inicio.elapsed(),
            });
        }
        informe.bloqueados.sort_by_key(|b| b.0);
        informe.danados = parcial.danados;
        informe.sin_marca = parcial.sin_marca;
        informe.tiempo = inicio.elapsed();
        Ok(informe)
    }
}

/// Windows avisa así de que el antivirus ha detectado el archivo (225) o ya lo ha quitado (226).
fn es_del_antivirus(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(225 | 226))
}

fn oculta(a: &Aviso) -> bool {
    matches!(a, Aviso::CaracteresInvisibles | Aviso::TextoInvertido)
}

/// Archivos creados en la carpeta segura que aún no se han aceptado. Se borran al soltarlo.
struct SinAceptar {
    raiz: PathBuf,
    ids: HashSet<String>,
}
impl Drop for SinAceptar {
    fn drop(&mut self) {
        for id in &self.ids {
            let _ = fs::remove_file(self.raiz.join(id));
        }
    }
}
