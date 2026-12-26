//! Abre un comprimido y decide qué elementos se pueden extraer.
use crate::proceso::Proceso;
use crate::{Contexto, ErrorOp, Marca, Resultado, fragmentos, sistema};
use politica::{Aviso, Limites, Motivo, avisos, clave, ruta_segura};
use protocolo::extractor::*;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Seek};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const FILE_SHARE_READ: u32 = 1;
/// Memoria máxima para los nombres de la lista.
const NOMBRES_MAX: usize = 64 << 20;

pub struct Elemento {
    /// Tal como viene en el comprimido. Para enseñarlo, usar `politica::visible`.
    pub nombre: String,
    /// Tamaño declarado; puede ser falso. `None` si el formato no lo dice.
    pub bytes: Option<u64>,
    pub cifrado: bool,
    pub carpeta: bool,
    /// Ruta relativa segura, o el motivo del bloqueo.
    pub ruta: Result<Vec<String>, Motivo>,
    pub avisos: Vec<Aviso>,
    pub modificado: Option<SystemTime>,
}

/// Cómo abrir un comprimido.
pub struct Apertura<'a> {
    pub limites: Limites,
    /// 1 para un archivo normal, 2 para uno hallado dentro de otro, etc.
    pub nivel: u8,
    /// Se guarda solo en memoria, mientras el comprimido siga abierto.
    pub clave: Option<Secreto>,
    pub cancelar: Option<&'a AtomicBool>,
    /// Nombre original, si en el disco tiene otro (carpeta segura).
    pub nombre: Option<&'a str>,
}
impl Default for Apertura<'_> {
    fn default() -> Self {
        Self {
            limites: Limites::default(),
            nivel: 1,
            clave: None,
            cancelar: None,
            nombre: None,
        }
    }
}

pub struct Comprimido {
    /// Uno, o todos sus fragmentos en orden.
    pub(crate) archivos: Vec<File>,
    pub(crate) formato: Formato,
    /// Si es un TAR comprimido, ya descomprimido al leer la lista. Windows la borra sola.
    pub(crate) copia: Option<File>,
    pub(crate) limites: Limites,
    pub(crate) marca: Option<Marca>,
    pub(crate) clave: Option<Secreto>,
    pub(crate) nivel: u8,
    pub(crate) nombre: String,
    pub ruta: PathBuf,
    pub elementos: Vec<Elemento>,
}

/// Mira solo los primeros bytes, en posiciones fijas.
fn formato(archivos: &mut [File], ruta: &Path) -> Resultado<Formato> {
    let mut cabecera = Vec::new();
    // El primer fragmento puede ser más corto que eso.
    for a in archivos {
        let faltan = 512 - cabecera.len() as u64;
        if faltan == 0 {
            break;
        }
        a.take(faltan)
            .read_to_end(&mut cabecera)
            .en("leer el comprimido")?;
        a.rewind().en("leer el comprimido")?;
    }
    const FIRMAS: &[(&[u8], Formato)] = &[
        (b"PK\x03\x04", Formato::Zip),
        (b"PK\x05\x06", Formato::Zip),
        // Dividido en fragmentos: lleva una marca delante.
        (b"PK\x07\x08PK\x03\x04", Formato::Zip),
        (b"7z\xBC\xAF\x27\x1C", Formato::SieteZ),
        (b"Rar!\x1A\x07", Formato::Rar),
        (b"\x1F\x8B\x08", Formato::Gz),
        (b"\xFD7zXZ\0", Formato::Xz),
        (b"\x28\xB5\x2F\xFD", Formato::Zst),
    ];
    if let Some((_, f)) = FIRMAS.iter().find(|(firma, _)| cabecera.starts_with(firma)) {
        return Ok(*f);
    }
    // Los tar muy antiguos no llevan firma: se admite la extensión y el extractor
    // comprobará la suma de control de cada cabecera.
    let tar = ruta
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tar"));
    if cabecera.get(257..262) == Some(b"ustar") || (tar && cabecera.len() == 512) {
        return Ok(Formato::Tar);
    }
    Err(ErrorOp::FormatoDesconocido)
}

fn ocupan(archivos: &[File]) -> Resultado<u64> {
    let mut n = 0u64;
    for a in archivos {
        n = n.saturating_add(a.metadata().en("leer el comprimido")?.len());
    }
    Ok(n)
}

/// GZ, XZ y ZST no guardan un nombre fiable: se usa el del propio comprimido.
fn nombre_interior(ruta: &Path) -> String {
    let nombre = ruta.file_name().unwrap_or_default().to_string_lossy();
    let quitada = nombre.rsplit_once('.').filter(|(base, ext)| {
        !base.is_empty()
            && ["gz", "xz", "zst"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
    });
    quitada.map_or_else(|| format!("{nombre}.extraido"), |(base, _)| base.to_owned())
}

/// Guarda huellas en vez de rutas completas, para que miles de rutas largas no
/// agoten la memoria. Impide que dos elementos acaben en el mismo sitio, o uno dentro de otro.
#[derive(Default)]
struct Ocupados(HashMap<u64, bool>, RandomState);
impl Ocupados {
    fn huella(&self, partes: &[String]) -> u64 {
        self.1.hash_one(clave(partes))
    }

    fn reservar(&mut self, partes: &[String], carpeta: bool) -> Result<(), Motivo> {
        for n in 1..partes.len() {
            if self.0.get(&self.huella(&partes[..n])) == Some(&false) {
                return Err(Motivo::Repetido);
            }
        }
        let propia = self.huella(partes);
        match self.0.get(&propia) {
            Some(true) if carpeta => return Ok(()),
            Some(_) => return Err(Motivo::Repetido),
            None => {}
        }
        for n in 1..partes.len() {
            let padre = self.huella(&partes[..n]);
            self.0.insert(padre, true);
        }
        self.0.insert(propia, carpeta);
        Ok(())
    }
}

fn evaluar(e: Entrada, ocupados: &mut Ocupados) -> Elemento {
    let carpeta = e.clase == Clase::Carpeta;
    let ruta = match e.clase {
        Clase::Enlace => Err(Motivo::Enlace),
        Clase::Especial => Err(Motivo::TipoEspecial),
        // «./» es la propia carpeta de destino: no hay nada que crear.
        Clase::Carpeta if matches!(e.nombre.as_str(), "." | "./") => Ok(Vec::new()),
        _ => ruta_segura(&e.nombre).and_then(|r| ocupados.reservar(&r, carpeta).map(|()| r)),
    };
    let avisos = match &ruta {
        Ok(r) if carpeta => avisos(r)
            .into_iter()
            .filter(|a| !matches!(a, Aviso::Ejecutable | Aviso::DobleExtension))
            .collect(),
        Ok(r) => avisos(r),
        Err(_) => Vec::new(),
    };
    Elemento {
        nombre: e.nombre,
        bytes: if carpeta { Some(0) } else { e.bytes },
        cifrado: e.cifrado && !carpeta,
        carpeta,
        ruta,
        avisos,
        modificado: e.modificado.and_then(|s| sistema::fecha(s, e.hora_local)),
    }
}

impl Comprimido {
    /// Para comprimidos cuya lista se ve sin contraseña pero cuyo contenido la pide.
    pub fn poner_clave(&mut self, clave: Secreto) {
        self.clave = Some(clave);
    }

    /// Nombre del comprimido entero, sin el número de fragmento.
    pub fn nombre(&self) -> &str {
        &self.nombre
    }

    pub fn fragmentos(&self) -> usize {
        self.archivos.len()
    }

    /// Lo que ocupa en el disco, con todos sus fragmentos.
    pub(crate) fn ocupa(&self) -> Resultado<u64> {
        ocupan(&self.archivos)
    }

    /// Si está dividido, `ruta` puede ser cualquiera de los fragmentos.
    pub fn abrir(ruta: &Path, ap: Apertura) -> Resultado<Self> {
        let limites = ap.limites;
        if ap.nivel > limites.nivel {
            return Err(ErrorOp::DemasiadoAnidado);
        }
        sistema::exigir_local(ruta)?;
        let (rutas, nombre, dividido) = match ap.nombre {
            // En la carpeta segura los nombres del disco no dicen nada.
            Some(n) => (vec![ruta.to_owned()], n.to_owned(), false),
            None => {
                let c = fragmentos::buscar(ruta)?;
                (c.rutas, c.nombre, c.dividido)
            }
        };
        let (mut archivos, mut marca) = (Vec::with_capacity(rutas.len()), None);
        for r in &rutas {
            if r != ruta {
                sistema::exigir_local(r)?;
            }
            // Mientras esté abierto nadie puede modificarlo ni cambiarlo por otro.
            let a = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(r)
                .en("abrir el comprimido")?;
            archivos.push(a);
            // Vale la del fragmento menos fiable.
            marca = marca.max(Marca::leer(r).en("leer la marca de Internet")?);
        }
        let formato = match formato(&mut archivos, Path::new(&nombre)) {
            Err(ErrorOp::FormatoDesconocido) if dividido => {
                return Err(ErrorOp::FragmentosIncompletos);
            }
            f => f?,
        };
        Self::leer_lista(archivos, formato, marca, nombre, ruta, ap).map_err(|e| match e {
            ErrorOp::Rechazado(FalloExtractor::Danado | FalloExtractor::VariosVolumenes)
                if dividido =>
            {
                ErrorOp::FragmentosIncompletos
            }
            e => e,
        })
    }

    fn leer_lista(
        archivos: Vec<File>,
        formato: Formato,
        marca: Option<Marca>,
        nombre: String,
        ruta: &Path,
        ap: Apertura,
    ) -> Resultado<Self> {
        let limites = ap.limites;
        let maximo = limites.maximo(ocupan(&archivos)?);
        let (mut copia, copia_max) = match formato {
            Formato::Gz | Formato::Xz | Formato::Zst => sistema::archivo_pasajero(&limites),
            _ => None,
        }
        .map_or((None, 0), |(a, max)| (Some(a), max.min(maximo)));
        let mut copiado = false;
        let mut p = Proceso::lanzar(limites.memoria)?;
        let prestada = match &copia {
            Some(a) => Some((p.prestar_escritura(a)?, copia_max)),
            None => None,
        };
        p.pedir(&Peticion::Abrir {
            archivos: p.prestar_lecturas(&archivos)?,
            formato,
            listar: true,
            elementos_max: limites.elementos,
            total_max: 0,
            lectura_max: maximo,
            clave: ap.clave.clone(),
            copia: prestada,
        })?;
        let mut elementos = Vec::new();
        let mut ocupados = Ocupados::default();
        let (mut nombres, mut leidos, mut ultima) = (0usize, 0u64, Instant::now());
        let mut medicion = Instant::now();
        let largo = |a: &Option<File>| match a {
            Some(a) => Ok(a.metadata().en("medir la copia temporal")?.len()),
            None => Ok(0),
        };
        loop {
            if ap.cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorOp::Cancelado);
            }
            match p.novedad(Duration::from_millis(100))? {
                Some(Novedad::Entrada(mut e)) => {
                    let suelto = matches!(formato, Formato::Gz | Formato::Xz | Formato::Zst);
                    if suelto && e.nombre.is_empty() {
                        e.nombre = nombre_interior(Path::new(&nombre));
                    }
                    nombres += e.nombre.len();
                    if elementos.len() >= limites.elementos as usize || nombres > NOMBRES_MAX {
                        return Err(ErrorOp::Rechazado(FalloExtractor::DemasiadosElementos));
                    }
                    elementos.push(evaluar(e, &mut ocupados));
                    ultima = Instant::now();
                }
                // Un TAR comprimido hay que descomprimirlo entero para ver la lista.
                Some(Novedad::Avance { bytes }) if bytes > 0 => {
                    leidos = leidos.saturating_add(bytes);
                    if leidos > maximo {
                        return Err(ErrorOp::Limite);
                    }
                    ultima = Instant::now();
                }
                // Se cree solo si es verdad y se había pedido.
                Some(Novedad::Copiado { bytes })
                    if !copiado && bytes <= copia_max && largo(&copia)? == bytes =>
                {
                    copiado = true;
                }
                Some(Novedad::Fin) => break,
                Some(_) => return Err(ErrorOp::ExtractorCaido("mensaje inesperado")),
                None if ultima.elapsed() > limites.silencio => {
                    return Err(ErrorOp::ExtractorCaido("no responde"));
                }
                None => {}
            }
            // Un extractor atacado podría seguir escribiendo: se mide de verdad.
            if medicion.elapsed() > Duration::from_millis(100) {
                medicion = Instant::now();
                if largo(&copia)? > copia_max {
                    return Err(ErrorOp::Limite);
                }
            }
        }
        p.terminar();
        if !copiado || largo(&copia)? > copia_max {
            copia = None;
        }
        Ok(Self {
            archivos,
            formato,
            copia,
            limites,
            marca,
            clave: ap.clave,
            nivel: ap.nivel,
            nombre,
            ruta: ruta.to_owned(),
            elementos,
        })
    }
}
