//! Prepara la carpeta de destino y coloca los archivos ya comprobados.
//! Colisiones, renombrado y control de enlaces adaptados de ZiFile (MIT, © 2026 ZiCode).
use crate::{Contexto, ErrorOp, Resultado, sistema};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ACCESO_DENEGADO: i32 = 5;
const EN_USO: i32 = 32;

/// Carpeta temporal dentro del propio destino: así hereda sus permisos y mover los
/// archivos es instantáneo. Se borra siempre, también al fallar o cancelar.
pub struct Temporal(pub PathBuf);
impl Temporal {
    pub fn nueva(destino: &Path) -> Resultado<Self> {
        for _ in 0..16 {
            let azar = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0u8);
            let ruta = destino.join(format!(".descompresor-{azar:016x}.tmp"));
            match fs::create_dir(&ruta) {
                Ok(()) => return Ok(Self(ruta)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(ErrorOp::Io("crear la carpeta temporal", e)),
            }
        }
        Err(ErrorOp::Io(
            "crear la carpeta temporal",
            io::ErrorKind::AlreadyExists.into(),
        ))
    }
    pub fn pieza(&self, indice: usize) -> PathBuf {
        self.0.join(format!("{indice:06}"))
    }
    /// Aquí se monta, ya con sus nombres, lo que cuelga de algo que aún no existe en el
    /// destino. Así se coloca con un solo movimiento en vez de uno por archivo.
    pub fn arbol(&self) -> PathBuf {
        self.0.join("arbol")
    }
}
impl Drop for Temporal {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `true` para enlaces simbólicos y junctions. Las carpetas de OneDrive no lo son.
fn es_enlace(m: &fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

#[derive(PartialEq, Eq)]
pub enum Hay {
    Nada,
    Carpeta,
    Archivo,
}

/// Qué hay ya en `raiz/partes`, sin atravesar nunca un enlace.
pub fn mirar(raiz: &Path, partes: &[String]) -> Resultado<Hay> {
    let mut ruta = raiz.to_owned();
    for (i, parte) in partes.iter().enumerate() {
        ruta.push(parte);
        let m = match fs::symlink_metadata(&ruta) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Hay::Nada),
            Err(e) => return Err(ErrorOp::Io("mirar el destino", e)),
        };
        let ultima = i + 1 == partes.len();
        if es_enlace(&m) && !ultima {
            return Err(ErrorOp::EnlaceEnDestino(ruta));
        }
        if ultima {
            return Ok(if m.is_dir() && !es_enlace(&m) {
                Hay::Carpeta
            } else {
                Hay::Archivo
            });
        }
        if !m.is_dir() {
            return Err(ErrorOp::DestinoOcupado(ruta));
        }
    }
    Ok(Hay::Carpeta)
}

/// Primer nombre libre: «foto (2).jpg», «foto (3).jpg»...
pub fn libre(raiz: &Path, partes: &[String], usados: &HashSet<String>) -> Resultado<Vec<String>> {
    let mut nuevas = partes.to_vec();
    let Some(ultima) = partes.last() else {
        return Ok(nuevas);
    };
    let (base, ext) = match ultima.rfind('.') {
        Some(i) if i > 0 => ultima.split_at(i),
        _ => (ultima.as_str(), ""),
    };
    for n in 2..10_000 {
        if let Some(u) = nuevas.last_mut() {
            *u = format!("{base} ({n}){ext}");
        }
        if !usados.contains(&politica::clave(&nuevas)) && mirar(raiz, &nuevas)? == Hay::Nada {
            return Ok(nuevas);
        }
    }
    Err(ErrorOp::DestinoOcupado(raiz.join(partes.join("\\"))))
}

/// Coloca los archivos. Si algo falla a medias, deja el destino como estaba.
pub struct Mudanza<'a> {
    raiz: &'a Path,
    temporal: &'a Temporal,
    carpetas: Vec<PathBuf>,
    /// Carpetas ya comprobadas, y si las hemos creado nosotros.
    conocidas: HashMap<PathBuf, bool>,
    movidos: Vec<(PathBuf, Option<PathBuf>)>,
    /// Árboles colocados enteros: dónde están y de dónde salieron.
    arboles: Vec<(PathBuf, PathBuf)>,
    completa: bool,
}

impl<'a> Mudanza<'a> {
    pub fn nueva(raiz: &'a Path, temporal: &'a Temporal) -> Self {
        Self {
            raiz,
            temporal,
            carpetas: Vec::new(),
            conocidas: HashMap::new(),
            movidos: Vec::new(),
            arboles: Vec::new(),
            completa: false,
        }
    }

    /// Crea las carpetas que falten.
    pub fn carpeta(&mut self, partes: &[String]) -> Resultado<PathBuf> {
        let mut ruta = self.raiz.to_owned();
        for parte in partes {
            ruta.push(parte);
            if self.conocidas.contains_key(&ruta) {
                continue;
            }
            let creada = fs::create_dir(&ruta);
            self.conocidas.insert(ruta.clone(), creada.is_ok());
            match creada {
                Ok(()) => self.carpetas.push(ruta.clone()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let m = fs::symlink_metadata(&ruta).en("mirar el destino")?;
                    if es_enlace(&m) {
                        return Err(ErrorOp::EnlaceEnDestino(ruta));
                    }
                    if !m.is_dir() {
                        return Err(ErrorOp::DestinoOcupado(ruta));
                    }
                }
                Err(e) => return Err(ErrorOp::Io("crear una carpeta", e)),
            }
        }
        Ok(ruta)
    }

    /// Coloca de una vez una carpeta o un archivo que cuelga directamente del destino.
    /// `false` si algún programa tiene abierto algo de dentro: hay que ir de uno en uno.
    pub fn arbol(&mut self, nombre: &str) -> Resultado<bool> {
        let (de, a) = (self.temporal.arbol().join(nombre), self.raiz.join(nombre));
        let limite = Instant::now() + Duration::from_secs(2);
        loop {
            match sistema::mover_sin_reemplazar(&de, &a) {
                Ok(()) => {
                    self.arboles.push((a, de));
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(ErrorOp::DestinoOcupado(a));
                }
                // Suele ser el antivirus, que acaba enseguida.
                Err(e) if matches!(e.raw_os_error(), Some(ACCESO_DENEGADO | EN_USO)) => {
                    // Windows también responde «acceso denegado» si el destino ya existe.
                    if fs::symlink_metadata(&a).is_ok() {
                        return Err(ErrorOp::DestinoOcupado(a));
                    }
                    if Instant::now() > limite {
                        return Ok(false);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(ErrorOp::Io("colocar una carpeta", e)),
            }
        }
    }

    pub fn archivo(
        &mut self,
        indice: usize,
        pieza: &Path,
        partes: &[String],
        reemplazar: bool,
    ) -> Resultado<()> {
        let Some((nombre, padres)) = partes.split_last() else {
            return Err(ErrorOp::ResultadoSospechoso);
        };
        let carpeta = self.carpeta(padres)?;
        let destino = carpeta.join(nombre);
        let mut respaldo = None;
        if reemplazar && fs::symlink_metadata(&destino).is_ok() {
            let r = self.temporal.0.join(format!("respaldo-{indice:06}"));
            sistema::mover_sin_reemplazar(&destino, &r).en("apartar el archivo anterior")?;
            respaldo = Some(r);
        }
        if let Err(e) = sistema::mover_sin_reemplazar(pieza, &destino) {
            if let Some(r) = respaldo {
                let _ = sistema::mover_sin_reemplazar(&r, &destino);
            }
            return Err(if e.kind() == io::ErrorKind::AlreadyExists {
                ErrorOp::DestinoOcupado(destino)
            } else {
                ErrorOp::Io("colocar un archivo", e)
            });
        }
        self.movidos.push((destino.clone(), respaldo));
        // Una carpeta que ya existía puede tener permisos propios.
        if !padres.is_empty() && self.conocidas.get(&carpeta) == Some(&false) {
            sistema::heredar_permisos(&destino).en("ajustar los permisos")?;
        }
        Ok(())
    }

    pub fn completar(mut self) {
        self.completa = true;
    }
}

impl Drop for Mudanza<'_> {
    fn drop(&mut self) {
        if self.completa {
            return;
        }
        for (destino, respaldo) in self.movidos.drain(..).rev() {
            let _ = fs::remove_file(&destino);
            if let Some(r) = respaldo {
                let _ = sistema::mover_sin_reemplazar(&r, &destino);
            }
        }
        // Vuelven a la carpeta temporal, que se borra entera.
        for (a, de) in self.arboles.drain(..).rev() {
            let _ = sistema::mover_sin_reemplazar(&a, &de);
        }
        // `remove_dir` solo borra carpetas vacías.
        for c in self.carpetas.drain(..).rev() {
            let _ = fs::remove_dir(c);
        }
    }
}
