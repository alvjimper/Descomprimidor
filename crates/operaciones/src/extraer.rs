//! Extracción completa: planificar, vigilar al extractor, comprobar y colocar.
use crate::destino::{Hay, Mudanza, Temporal, libre, mirar};
use crate::paralelo::{Cerradores, repartir};
use crate::proceso::Proceso;
use crate::{Comprimido, Contexto, ErrorOp, Resultado, sistema};
use politica::{Motivo, clave};
use protocolo::extractor::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Archivos abiertos a la vez, y cuántos se crean de una vez.
const EN_VUELO: usize = 256;
const TANDA: usize = 128;
/// Archivos ya entregados que se vuelven a medir cada vez.
const REPASO: usize = 128;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Conflicto {
    /// Devuelve `ErrorOp::YaExisten` sin tocar nada.
    #[default]
    Preguntar,
    Omitir,
    Renombrar,
    Reemplazar,
}

#[derive(Debug, Clone, Copy)]
pub struct Progreso {
    pub bytes: u64,
    /// Total declarado: sirve para estimar, no para decidir. `None` si no se sabe.
    pub total: Option<u64>,
    pub archivos: usize,
    pub de: usize,
    pub transcurrido: Duration,
}
impl Progreso {
    pub fn por_segundo(&self) -> f64 {
        self.bytes as f64 / self.transcurrido.as_secs_f64().max(0.001)
    }
    pub fn restante(&self) -> Option<Duration> {
        let v = self.por_segundo();
        let falta = self.total?.checked_sub(self.bytes)?;
        (v > 0.0).then(|| Duration::try_from_secs_f64(falta as f64 / v).ok())?
    }
}

#[derive(Default)]
pub struct Opciones<'a> {
    /// Posiciones en `elementos`. `None` extrae todo.
    pub seleccion: Option<HashSet<usize>>,
    pub conflicto: Conflicto,
    /// El usuario ya vio los avisos de ejecutables y nombres engañosos.
    pub aceptar_avisos: bool,
    pub cancelar: Option<&'a AtomicBool>,
    pub progreso: Option<&'a mut dyn FnMut(Progreso)>,
}

#[derive(Debug, Default)]
pub struct Informe {
    pub archivos: usize,
    pub carpetas: usize,
    pub bytes: u64,
    pub omitidos: Vec<usize>,
    pub renombrados: Vec<(usize, PathBuf)>,
    pub bloqueados: Vec<(usize, Motivo)>,
    pub danados: Vec<(usize, FalloExtractor)>,
    /// El disco de destino no admite la marca de Internet.
    pub sin_marca: bool,
    pub tiempo: Duration,
}

pub(crate) struct Pieza {
    pub indice: usize,
    pub partes: Vec<String>,
    pub reemplazar: bool,
    /// Bytes reales, cuando termina bien.
    pub bytes: Option<u64>,
    /// Cuelga de algo que aún no existe: se prepara ya con su nombre definitivo.
    pub en_arbol: bool,
    /// Sitio definitivo ya decidido (carpeta segura).
    pub fijo: Option<PathBuf>,
}
impl Pieza {
    pub(crate) fn sitio(&self, t: &Temporal) -> PathBuf {
        if let Some(f) = &self.fijo {
            f.clone()
        } else if self.en_arbol {
            t.arbol().join(self.partes.join("\\"))
        } else {
            t.pieza(self.indice)
        }
    }
}

/// Ruta de una carpeta, y si cuelga de algo que aún no existe.
type Carpeta = (Vec<String>, bool);

/// Borra las carpetas de destino que creamos si al final no se usan.
struct CarpetaDestino {
    creadas: Vec<PathBuf>,
}
impl CarpetaDestino {
    fn preparar(destino: &Path) -> Resultado<(Self, PathBuf)> {
        let mut faltan: Vec<PathBuf> = destino
            .ancestors()
            .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
            .map(Path::to_owned)
            .collect();
        fs::create_dir_all(destino).en("crear la carpeta de destino")?;
        faltan.shrink_to_fit();
        let s = Self { creadas: faltan };
        let real = destino.canonicalize().en("abrir la carpeta de destino")?;
        Ok((s, real))
    }
}
impl Drop for CarpetaDestino {
    fn drop(&mut self) {
        // De dentro afuera, y solo si están vacías.
        for c in &self.creadas {
            if fs::remove_dir(c).is_err() {
                break;
            }
        }
    }
}

impl Comprimido {
    pub fn extraer(&self, destino: &Path, mut op: Opciones) -> Resultado<Informe> {
        sistema::exigir_local(destino)?;
        let inicio = Instant::now();
        let mut informe = Informe::default();
        let elegido = |i: &usize| op.seleccion.as_ref().is_none_or(|s| s.contains(i));

        let (mut riesgos, mut cifrados) = (Vec::new(), false);
        for i in (0..self.elementos.len()).filter(elegido) {
            let e = &self.elementos[i];
            if let Err(m) = e.ruta {
                informe.bloqueados.push((i, m));
            } else {
                cifrados |= e.cifrado;
                if !e.avisos.is_empty() {
                    riesgos.push(i);
                }
            }
        }
        if !op.aceptar_avisos && !riesgos.is_empty() {
            return Err(ErrorOp::NecesitaConfirmacion(riesgos));
        }
        if cifrados && self.clave.is_none() {
            return Err(ErrorOp::NecesitaClave);
        }

        let (_destino, raiz) = CarpetaDestino::preparar(destino)?;
        let (mut piezas, carpetas) =
            self.planificar(&raiz, &elegido, op.conflicto, &mut informe)?;
        let (maximo, total) = self.presupuesto(&raiz, &piezas)?;

        let temporal = Temporal::nueva(&raiz)?;
        if !piezas.is_empty() {
            self.vigilar(
                &temporal,
                &mut piezas,
                maximo,
                total,
                inicio,
                &mut op,
                &mut informe,
            )?;
        }

        // El extractor ya no existe: lo que se compruebe ahora no puede cambiar.
        repartir(piezas.len(), op.cancelar, |n| {
            let p = &piezas[n];
            p.bytes
                .map_or(Ok(()), |b| self.rematar(&p.sitio(&temporal), p.indice, b))
        })?;

        let mut mudanza = Mudanza::nueva(&raiz, &temporal);
        // Lo que cuelga de algo nuevo va de una vez; lo demás, de uno en uno.
        // Se distinguen por su nombre exacto: Windows separa algunas letras que `clave` junta.
        let mut enteros: BTreeMap<&str, bool> = BTreeMap::new();
        for (c, nueva) in &carpetas {
            informe.carpetas += 1;
            if *nueva {
                fs::create_dir_all(temporal.arbol().join(c.join("\\"))).en("crear una carpeta")?;
                enteros.insert(&c[0], false);
            }
        }
        let bien = || piezas.iter().filter(|p| p.bytes.is_some());
        for p in bien().filter(|p| p.en_arbol) {
            enteros.insert(&p.partes[0], false);
        }
        let mut ya: HashSet<String> = HashSet::new();
        for (nombre, colocado) in &mut enteros {
            if op.cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorOp::Cancelado);
            }
            // «Docs» y «docs» suelen ser la misma carpeta: ya se fue con la primera.
            let igual = clave(&[(*nombre).to_owned()]);
            let falta = fs::symlink_metadata(temporal.arbol().join(nombre))
                .is_err_and(|e| e.kind() == ErrorKind::NotFound);
            *colocado = (falta && ya.contains(&igual)) || mudanza.arbol(nombre)?;
            if *colocado {
                ya.insert(igual);
            }
        }
        let colocado = |partes: &[String]| enteros.get(partes[0].as_str()) == Some(&true);
        for (c, _) in carpetas.iter().filter(|(c, _)| !colocado(c)) {
            mudanza.carpeta(c)?;
        }
        for p in bien() {
            if op.cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorOp::Cancelado);
            }
            if !p.en_arbol || !colocado(&p.partes) {
                mudanza.archivo(p.indice, &p.sitio(&temporal), &p.partes, p.reemplazar)?;
            }
            informe.archivos += 1;
            informe.bytes += p.bytes.unwrap_or(0);
        }
        mudanza.completar();
        informe.tiempo = inicio.elapsed();
        Ok(informe)
    }

    /// Bytes que se pueden escribir como máximo, y los que el comprimido anuncia.
    pub(crate) fn presupuesto(
        &self,
        raiz: &Path,
        piezas: &[Pieza],
    ) -> Resultado<(u64, Option<u64>)> {
        let tamanos = piezas.iter().map(|p| self.elementos[p.indice].bytes);
        let conocido = tamanos.clone().all(|b| b.is_some());
        let declarado = tamanos.flatten().fold(0u64, u64::saturating_add);
        let total = conocido.then_some(declarado);
        let comprimido = self.ocupa()?;
        let espacio = sistema::espacio_libre(raiz)
            .en("medir el espacio libre")?
            .saturating_sub(self.limites.reserva);
        if declarado > espacio {
            return Err(ErrorOp::SinEspacio);
        }
        let maximo = self.limites.maximo(comprimido);
        if declarado > maximo {
            return Err(ErrorOp::Limite);
        }
        Ok((maximo.min(espacio), total))
    }

    /// Decide el sitio de cada archivo antes de escribir nada.
    fn planificar(
        &self,
        raiz: &Path,
        elegido: &dyn Fn(&usize) -> bool,
        conflicto: Conflicto,
        informe: &mut Informe,
    ) -> Resultado<(Vec<Pieza>, Vec<Carpeta>)> {
        let (mut piezas, mut carpetas, mut existen) = (Vec::new(), Vec::new(), Vec::new());
        let mut usados: HashSet<String> = self
            .elementos
            .iter()
            .filter_map(|e| e.ruta.as_ref().ok())
            .map(|r| clave(r))
            .collect();
        // Si lo primero de cada ruta aún no existe en el destino.
        let mut nuevos: HashMap<String, bool> = HashMap::new();
        let mut nuevo = |partes: &[String]| -> Resultado<bool> {
            let primero = &partes[..1];
            if let Some(n) = nuevos.get(&primero[0]) {
                return Ok(*n);
            }
            let n = mirar(raiz, primero)? == Hay::Nada;
            nuevos.insert(primero[0].clone(), n);
            Ok(n)
        };
        for i in (0..self.elementos.len()).filter(elegido) {
            let e = &self.elementos[i];
            let Ok(ruta) = &e.ruta else { continue };
            if ruta.is_empty() {
                continue;
            }
            let es_nuevo = nuevo(ruta)?;
            let hay = if es_nuevo {
                Hay::Nada
            } else {
                mirar(raiz, ruta)?
            };
            if e.carpeta {
                if hay == Hay::Archivo {
                    return Err(ErrorOp::DestinoOcupado(raiz.join(ruta.join("\\"))));
                }
                carpetas.push((ruta.clone(), es_nuevo));
                continue;
            }
            let mut p = Pieza {
                indice: i,
                partes: ruta.clone(),
                reemplazar: false,
                bytes: None,
                en_arbol: es_nuevo,
                fijo: None,
            };
            if hay != Hay::Nada {
                let sitio = raiz.join(ruta.join("\\"));
                match conflicto {
                    Conflicto::Preguntar => {
                        existen.push(sitio);
                        continue;
                    }
                    Conflicto::Omitir => {
                        informe.omitidos.push(i);
                        continue;
                    }
                    Conflicto::Renombrar => {
                        p.partes = libre(raiz, ruta, &usados)?;
                        p.en_arbol = nuevo(&p.partes)?;
                        usados.insert(clave(&p.partes));
                        informe
                            .renombrados
                            .push((i, raiz.join(p.partes.join("\\"))));
                    }
                    // Nunca se sustituye una carpeta entera por un archivo.
                    Conflicto::Reemplazar if hay == Hay::Carpeta => {
                        return Err(ErrorOp::DestinoOcupado(sitio));
                    }
                    Conflicto::Reemplazar => p.reemplazar = true,
                }
            }
            piezas.push(p);
        }
        if existen.is_empty() {
            Ok((piezas, carpetas))
        } else {
            Err(ErrorOp::YaExisten(existen))
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn vigilar(
        &self,
        temporal: &Temporal,
        piezas: &mut [Pieza],
        maximo: u64,
        total: Option<u64>,
        inicio: Instant,
        op: &mut Opciones,
        informe: &mut Informe,
    ) -> Resultado<()> {
        let comprimido = self.ocupa()?;
        let mut p = Proceso::lanzar(self.limites.memoria)?;
        p.pedir(&Peticion::Abrir {
            archivos: match &self.copia {
                Some(c) => vec![p.prestar_lectura(c)?],
                None => p.prestar_lecturas(&self.archivos)?,
            },
            formato: if self.copia.is_some() {
                Formato::Tar
            } else {
                self.formato
            },
            listar: false,
            elementos_max: self.limites.elementos,
            total_max: maximo,
            lectura_max: self.limites.maximo(comprimido),
            clave: self.clave.clone(),
            copia: None,
        })?;

        let cerradores = Cerradores::nuevos();
        let mut carpetas: HashSet<PathBuf> = HashSet::new();
        let mut fallidos = Vec::new();
        // Lo entregado no debe cambiar, pero el extractor conserva su acceso hasta el final.
        let mut entregados: Vec<(usize, u64)> = Vec::new();
        let mut repasar = 0;
        let mut en_vuelo: HashMap<u32, (usize, File)> = HashMap::new();
        let (mut siguiente, mut avisado) = (0, false);
        let (mut terminados, mut escritos, mut anunciados, mut medidos) =
            (0usize, 0u64, 0u64, 0u64);
        let (mut movimiento, mut medicion) = (Instant::now(), Instant::now());
        loop {
            if en_vuelo.len() <= EN_VUELO - TANDA && siguiente < piezas.len() {
                // Crear archivos es lo más lento cuando hay miles: se reparte.
                let tanda = &piezas[siguiente..piezas.len().min(siguiente + TANDA)];
                let sitios: Vec<PathBuf> = tanda.iter().map(|p| p.sitio(temporal)).collect();
                let nuevas: Vec<&Path> = tanda
                    .iter()
                    .zip(&sitios)
                    .filter(|(p, _)| p.en_arbol)
                    .filter_map(|(_, s)| s.parent())
                    .filter(|c| carpetas.insert(c.to_path_buf()))
                    .collect();
                repartir(nuevas.len(), None, |n| {
                    fs::create_dir_all(nuevas[n]).en("crear una carpeta")
                })?;
                let archivos = repartir(sitios.len(), None, |n| self.crear(&sitios[n]))?;
                for (archivo, marcado) in archivos {
                    informe.sin_marca |= !marcado;
                    let indice = piezas[siguiente].indice as u32;
                    p.pedir(&Peticion::Extraer {
                        indice,
                        destino: p.prestar_escritura(&archivo)?,
                    })?;
                    en_vuelo.insert(indice, (siguiente, archivo));
                    siguiente += 1;
                }
            }
            if siguiente == piezas.len() && !avisado {
                p.pedir(&Peticion::Fin)?;
                avisado = true;
            }

            let novedad = p.novedad(Duration::from_millis(50))?;
            if novedad.is_some() {
                movimiento = Instant::now();
            }
            match novedad {
                Some(Novedad::Avance { bytes }) => anunciados = anunciados.saturating_add(bytes),
                Some(Novedad::Hecho { indice, bytes }) => {
                    let (n, archivo) = en_vuelo
                        .remove(&indice)
                        .ok_or(ErrorOp::ExtractorCaido("mensaje inesperado"))?;
                    if archivo.metadata().en("medir un archivo")?.len() != bytes {
                        return Err(ErrorOp::ResultadoSospechoso);
                    }
                    cerradores.cerrar(archivo);
                    entregados.push((n, bytes));
                    piezas[n].bytes = Some(bytes);
                    escritos = escritos.saturating_add(bytes);
                    terminados += 1;
                }
                // Con una clave equivocada no se entrega nada: se puede volver a probar.
                Some(Novedad::Fallido {
                    fallo: FalloExtractor::ClaveIncorrecta,
                    ..
                }) => return Err(ErrorOp::ClaveIncorrecta),
                Some(Novedad::Fallido { indice, fallo }) => {
                    let (n, archivo) = en_vuelo
                        .remove(&indice)
                        .ok_or(ErrorOp::ExtractorCaido("mensaje inesperado"))?;
                    // También cuenta para el tope, y se devuelve el sitio al momento.
                    let largo = archivo.metadata().en("medir un archivo")?.len();
                    escritos = escritos.saturating_add(largo);
                    archivo.set_len(0).en("vaciar un archivo dañado")?;
                    drop(archivo);
                    entregados.push((n, 0));
                    fallidos.push(piezas[n].sitio(temporal));
                    informe.danados.push((indice as usize, fallo));
                    terminados += 1;
                }
                Some(Novedad::Fin) if en_vuelo.is_empty() && avisado => break,
                Some(_) => return Err(ErrorOp::ExtractorCaido("mensaje inesperado")),
                None => {}
            }

            if op.cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorOp::Cancelado);
            }
            if medicion.elapsed() > Duration::from_millis(100) {
                medicion = Instant::now();
                // Pase lo que pase, el disco no se llena.
                let libre = sistema::espacio_libre(&temporal.0).en("medir el espacio libre")?;
                if libre < self.limites.reserva / 2 {
                    return Err(ErrorOp::SinEspacio);
                }
                // Por turnos: con miles de archivos, medirlos todos cada vez frenaría mucho.
                for _ in 0..entregados.len().min(REPASO) {
                    repasar = (repasar + 1) % entregados.len();
                    let (n, bytes) = entregados[repasar];
                    // El antivirus puede haberlo quitado; eso se trata al final.
                    if fs::metadata(piezas[n].sitio(temporal)).is_ok_and(|m| m.len() != bytes) {
                        return Err(ErrorOp::ResultadoSospechoso);
                    }
                }
                // Se miden los archivos de verdad: no basta con lo que diga el extractor.
                let abiertos: u64 = en_vuelo
                    .values()
                    .filter_map(|(_, a)| a.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                let ahora = escritos.saturating_add(abiertos);
                if ahora > maximo {
                    return Err(ErrorOp::Limite);
                }
                if ahora != medidos {
                    movimiento = Instant::now();
                }
                medidos = ahora;
                if movimiento.elapsed() > self.limites.silencio {
                    return Err(ErrorOp::ExtractorCaido("no responde"));
                }
                if let Some(f) = op.progreso.as_mut() {
                    f(Progreso {
                        bytes: anunciados.min(total.unwrap_or(medidos)),
                        total,
                        archivos: terminados,
                        de: piezas.len(),
                        transcurrido: inicio.elapsed(),
                    });
                }
            }
        }
        p.terminar();
        drop(cerradores);
        // No deben quedar ni los archivos que fallaron ni sus carpetas vacías.
        let arbol = temporal.arbol();
        for f in fallidos {
            fs::remove_file(&f).en("borrar un archivo dañado")?;
            for c in f.ancestors().skip(1).take_while(|c| *c != arbol) {
                if !c.starts_with(&arbol) || fs::remove_dir(c).is_err() {
                    break;
                }
            }
        }
        if escritos > maximo {
            return Err(ErrorOp::Limite);
        }
        if let Some(f) = op.progreso.as_mut() {
            f(Progreso {
                bytes: total.unwrap_or(escritos),
                total,
                archivos: terminados,
                de: piezas.len(),
                transcurrido: inicio.elapsed(),
            });
        }
        Ok(())
    }

    /// Crea el archivo vacío y le pone la marca de Internet antes de que haya nada dentro.
    /// Devuelve `false` si el disco no admite la marca.
    fn crear(&self, sitio: &Path) -> Resultado<(File, bool)> {
        let archivo = match File::create_new(sitio) {
            // Dos nombres que Windows considera iguales.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                return Err(ErrorOp::DestinoOcupado(sitio.to_owned()));
            }
            a => a.en("crear un archivo temporal")?,
        };
        let marcado = self.marca.is_none_or(|m| m.poner(sitio).is_ok());
        Ok((archivo, marcado))
    }

    /// Última comprobación y fecha, antes de que nadie lo vea.
    pub(crate) fn rematar(&self, pieza: &Path, indice: usize, bytes: u64) -> Resultado<()> {
        // Solo se piden los datos del archivo, no su contenido: así el antivirus no
        // vuelve a revisarlo entero, que ya lo hizo al cerrarse.
        let archivo = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(pieza)
            .en("comprobar un archivo")?;
        if !sistema::es_archivo_normal(&archivo, bytes).en("comprobar un archivo")? {
            return Err(ErrorOp::ResultadoSospechoso);
        }
        if let Some(f) = self.elementos[indice].modificado {
            archivo.set_modified(f).en("poner la fecha")?;
        }
        Ok(())
    }
}
