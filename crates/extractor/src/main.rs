//! Proceso extractor. Vive en la jaula más estricta: recibe un acceso de lectura
//! al comprimido y, por cada elemento, uno de escritura a un archivo vacío.
//! No recibe rutas ni puede abrir, crear o borrar nada por su cuenta.
#![windows_subsystem = "windows"]

mod accesos;
mod cierre;
mod flujo;
mod formato_rar;
mod formato_siete;
mod formato_tar;
mod formato_zip;
mod lector;

use cierre::Cierres;
use lector::Lector;
use protocolo::extractor::*;
use protocolo::{escribir, recibir_hasta};
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

type Resultado<T> = Result<T, FalloExtractor>;

/// Bloque de copia. Grande para ir rápido, pequeño para no gastar memoria.
const BLOQUE: usize = 256 << 10;
const AVISAR_CADA: u64 = 4 << 20;
const LATIDO_CADA: u64 = 64 << 20;
/// Memoria máxima para un diccionario de descompresión.
const DICCIONARIO_MAX: u64 = 1 << 30;
/// Lo que pueden gastar entre todos los hilos que descomprimen un mismo flujo. El
/// proceso entero tiene un tope de 2 GB.
const MEMORIA_HILOS: u64 = 1300 << 20;

/// Cierra el proceso.
fn salir(codigo: i32) -> ! {
    std::process::exit(codigo)
}

struct Salida(Mutex<BufWriter<Box<dyn Write + Send>>>);
impl Salida {
    fn nueva(a: impl Write + Send + 'static) -> Arc<Self> {
        Arc::new(Self(Mutex::new(BufWriter::with_capacity(
            64 << 10,
            Box::new(a),
        ))))
    }
    fn anotar(&self, n: &Novedad, enviar_ya: bool) {
        let mut s = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let r = escribir(&mut *s, n, MENSAJE_EXTRACTOR_MAX);
        if r.and_then(|()| if enviar_ya { s.flush() } else { Ok(()) })
            .is_err()
        {
            // El principal ya no escucha: no tiene sentido seguir.
            salir(2);
        }
    }
    fn decir(&self, n: &Novedad) {
        self.anotar(n, true);
    }
}

struct Trabajo {
    indice: u32,
    destino: File,
}

/// Cuenta los bytes reales entre todos los hilos.
struct Contador {
    total: AtomicU64,
    max: u64,
}
impl Contador {
    fn sumar(&self, n: u64) -> Resultado<()> {
        if self.total.fetch_add(n, Ordering::Relaxed).saturating_add(n) > self.max {
            return Err(FalloExtractor::DemasiadosBytes);
        }
        Ok(())
    }
}

/// Detiene todo cuando no hay forma de devolver el error por el camino normal.
fn abortar(salida: &Salida, fallo: FalloExtractor) -> ! {
    salida.decir(&Novedad::Fatal(fallo));
    salir(1)
}

fn nucleos() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// Lee sin guardar, avisando de que sigue vivo.
fn descartar(
    origen: &mut (impl Read + ?Sized),
    salida: &Salida,
    bloque: &mut [u8],
) -> io::Result<()> {
    let mut leidos = 0;
    loop {
        let n = origen.read(bloque)?;
        if n == 0 {
            return Ok(());
        }
        leidos += n as u64;
        if leidos >= LATIDO_CADA {
            leidos = 0;
            salida.decir(&Novedad::Avance { bytes: 0 });
        }
    }
}

/// Segundos desde 1970 de una fecha del calendario (algoritmo de H. Hinnant).
fn segundos((ano, mes, dia, h, m, s): (u16, u8, u8, u8, u8, u8)) -> i64 {
    let (mes, dia) = (i64::from(mes), i64::from(dia));
    let ano = i64::from(ano) - i64::from(mes <= 2);
    let era = ano.div_euclid(400);
    let ano_era = ano - era * 400;
    let dia_ano = (153 * (mes + if mes > 2 { -3 } else { 9 }) + 2) / 5 + dia - 1;
    let dia_era = ano_era * 365 + ano_era / 4 - ano_era / 100 + dia_ano;
    let dias = era * 146_097 + dia_era - 719_468;
    dias * 86_400 + i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(s)
}

/// Clase según el modo de Unix guardado en el comprimido (0 si no hay).
fn clase_unix(modo: u32) -> Option<Clase> {
    match modo & 0o170_000 {
        0 | 0o100_000 => None,
        0o040_000 => Some(Clase::Carpeta),
        0o120_000 => Some(Clase::Enlace),
        _ => Some(Clase::Especial),
    }
}

fn copiar(
    origen: &mut (impl Read + ?Sized),
    destino: &mut File,
    c: &Contador,
    salida: &Salida,
    bloque: &mut [u8],
) -> Resultado<u64> {
    let (mut bytes, mut sin_avisar) = (0u64, 0u64);
    loop {
        let n = match origen.read(bloque) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(FalloExtractor::Danado),
        };
        let n64 = n as u64;
        c.sumar(n64)?;
        let datos = bloque.get(..n).ok_or(FalloExtractor::Danado)?;
        destino
            .write_all(datos)
            .map_err(|_| FalloExtractor::Escritura)?;
        bytes += n64;
        sin_avisar += n64;
        if sin_avisar >= AVISAR_CADA {
            salida.decir(&Novedad::Avance { bytes: sin_avisar });
            sin_avisar = 0;
        }
    }
    if sin_avisar > 0 {
        salida.anotar(&Novedad::Avance { bytes: sin_avisar }, false);
    }
    Ok(bytes)
}

/// `false` si el fallo afecta a toda la operación.
fn contar(salida: &Salida, indice: u32, r: Resultado<u64>) -> bool {
    match r {
        Ok(bytes) => salida.decir(&Novedad::Hecho { indice, bytes }),
        Err(
            f @ (FalloExtractor::DemasiadosBytes
            | FalloExtractor::Escritura
            | FalloExtractor::Protocolo),
        ) => {
            salida.decir(&Novedad::Fatal(f));
            return false;
        }
        Err(fallo) => salida.decir(&Novedad::Fallido { indice, fallo }),
    }
    true
}

fn recortar(mut nombre: String) -> String {
    if nombre.len() > NOMBRE_MAX {
        let corte = (0..=NOMBRE_MAX).rev().find(|i| nombre.is_char_boundary(*i));
        nombre.truncate(corte.unwrap_or(0));
    }
    nombre
}

fn listar_todo(
    formato: Formato,
    lector: Lector,
    clave: Option<&Secreto>,
    (max, lectura_max): (u32, u64),
    copia: Option<flujo::Copia>,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    match formato {
        Formato::Zip => formato_zip::listar(&mut formato_zip::abrir(lector, max)?, salida)?,
        Formato::Tar => drop(formato_tar::listar(
            formato_tar::con_saltos(lector),
            salida,
            max,
        )?),
        Formato::SieteZ => formato_siete::listar(lector, clave, salida, max)?,
        Formato::Rar => formato_rar::listar(lector, clave, salida, max)?,
        Formato::Gz | Formato::Xz | Formato::Zst => {
            flujo::listar(formato, lector, salida, max, lectura_max, copia)?
        }
    }
    Ok(())
}

fn extraer_todo(
    formato: Formato,
    lector: Lector,
    clave: Option<&Secreto>,
    (elementos_max, lectura_max): (u32, u64),
    rx: Receiver<Trabajo>,
    c: &Arc<Contador>,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    match formato {
        Formato::Zip => {
            let zip = formato_zip::abrir(lector, elementos_max)?;
            formato_zip::trabajar(zip, clave, rx, c, salida);
        }
        Formato::Tar => drop(formato_tar::trabajar(
            formato_tar::con_saltos(lector),
            rx,
            c,
            salida,
        )?),
        Formato::SieteZ => formato_siete::trabajar(lector, clave, rx, c, salida)?,
        Formato::Rar => formato_rar::trabajar(lector, clave, elementos_max, rx, c, salida)?,
        Formato::Gz | Formato::Xz | Formato::Zst => {
            flujo::trabajar(formato, lector, lectura_max, rx, c, salida)?
        }
    }
    Ok(())
}

fn atender(salida: &Arc<Salida>) -> Resultado<()> {
    let mut entrada = io::stdin();
    let mut pedir = move || recibir_hasta::<Peticion>(&mut entrada, MENSAJE_EXTRACTOR_MAX);
    let Ok(Peticion::Abrir {
        archivos,
        formato,
        listar,
        elementos_max,
        total_max,
        lectura_max,
        clave,
        copia,
    }) = pedir()
    else {
        return Err(FalloExtractor::Protocolo);
    };
    let archivos: Option<Vec<File>> = archivos.into_iter().map(accesos::recibir).collect();
    let archivos = archivos
        .filter(|a| !a.is_empty())
        .ok_or(FalloExtractor::Protocolo)?;
    let lector = Lector::nuevo(archivos).map_err(|_| FalloExtractor::Danado)?;
    let clave = clave.as_ref();
    if listar {
        let copia = match copia {
            Some((a, max)) => Some(flujo::Copia::nueva(
                accesos::recibir(a).ok_or(FalloExtractor::Protocolo)?,
                max,
            )),
            None => None,
        };
        listar_todo(
            formato,
            lector,
            clave,
            (elementos_max, lectura_max),
            copia,
            salida,
        )?;
        salida.decir(&Novedad::Fin);
        return Ok(());
    }

    let (tx, rx) = sync_channel(64);
    let c = Arc::new(Contador {
        total: AtomicU64::new(0),
        max: total_max,
    });
    std::thread::spawn(move || {
        loop {
            match pedir() {
                Ok(Peticion::Extraer { indice, destino }) => {
                    let Some(destino) = accesos::recibir(destino) else {
                        salir(2)
                    };
                    if tx.send(Trabajo { indice, destino }).is_err() {
                        break;
                    }
                }
                Ok(Peticion::Fin) => break,
                _ => salir(2),
            }
        }
    });
    extraer_todo(
        formato,
        lector,
        clave,
        (elementos_max, lectura_max),
        rx,
        &c,
        salida,
    )?;
    salida.decir(&Novedad::Fin);
    Ok(())
}

fn main() {
    // Un fallo inesperado en cualquier hilo cierra todo y el principal lo detecta.
    // Se sale sin informe de errores de Windows, que podría copiar la memoria.
    std::panic::set_hook(Box::new(|_| salir(3)));
    let salida = Salida::nueva(io::stdout());
    if let Err(f) = atender(&salida) {
        abortar(&salida, f);
    }
}
