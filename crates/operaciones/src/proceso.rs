//! Conversación con el extractor enjaulado.
use crate::{Contexto, ErrorOp, Resultado};
use aislamiento::{Config, Jaula, lanzar, mitigacion};
use protocolo::extractor::*;
use protocolo::{escribir, recibir_hasta};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

pub struct Proceso {
    jaula: Jaula,
    entrada: File,
    novedades: Receiver<io::Result<Novedad>>,
}

fn programa() -> Resultado<PathBuf> {
    Ok(std::env::current_exe()
        .en("localizar el programa")?
        .with_file_name("extractor.exe"))
}

impl Proceso {
    pub fn lanzar(memoria: usize) -> Resultado<Self> {
        let programa = programa()?;
        let mut cfg = Config::nueva(&programa, &[]);
        cfg.memoria_max = memoria;
        // No dibuja ni reproduce nada, así que admite el máximo aislamiento.
        cfg.extra = mitigacion::SIN_WIN32K;
        let mut jaula = lanzar(&cfg).map_err(ErrorOp::Aislamiento)?;
        let (Some(entrada), Some(salida)) = (jaula.entrada.take(), jaula.salida.take()) else {
            return Err(ErrorOp::ExtractorCaido("sin canal"));
        };
        // Cola limitada: un extractor atacado no puede llenar la memoria del principal.
        let (tx, novedades) = sync_channel(1024);
        std::thread::spawn(move || {
            let mut salida = BufReader::with_capacity(64 << 10, salida);
            loop {
                let n = recibir_hasta(&mut salida, MENSAJE_EXTRACTOR_MAX);
                let fin = n.is_err();
                if tx.send(n).is_err() || fin {
                    break;
                }
            }
        });
        Ok(Self {
            jaula,
            entrada,
            novedades,
        })
    }

    pub fn pedir(&mut self, p: &Peticion) -> Resultado<()> {
        escribir(&mut self.entrada, p, MENSAJE_EXTRACTOR_MAX)
            .and_then(|()| self.entrada.flush())
            .map_err(|_| ErrorOp::ExtractorCaido("se cerró"))
    }

    /// `None` si aún no hay nada nuevo.
    pub fn novedad(&self, espera: Duration) -> Resultado<Option<Novedad>> {
        match self.novedades.recv_timeout(espera) {
            Ok(Ok(Novedad::Fatal(FalloExtractor::Cifrado))) => Err(ErrorOp::NecesitaClave),
            Ok(Ok(Novedad::Fatal(FalloExtractor::ClaveIncorrecta))) => {
                Err(ErrorOp::ClaveIncorrecta)
            }
            Ok(Ok(Novedad::Fatal(f))) => Err(ErrorOp::Rechazado(f)),
            Ok(Ok(n)) => Ok(Some(n)),
            Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidData => {
                Err(ErrorOp::ExtractorCaido("mensaje no válido"))
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                Err(ErrorOp::ExtractorCaido("se cerró"))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
        }
    }

    pub fn prestar_lectura(&self, a: &File) -> Resultado<u64> {
        self.jaula.prestar_lectura(a).map_err(ErrorOp::Aislamiento)
    }
    pub fn prestar_lecturas(&self, archivos: &[File]) -> Resultado<Vec<u64>> {
        archivos.iter().map(|a| self.prestar_lectura(a)).collect()
    }
    pub fn prestar_escritura(&self, a: &File) -> Resultado<u64> {
        self.jaula
            .prestar_escritura(a)
            .map_err(ErrorOp::Aislamiento)
    }
    /// Tras esto ya no puede tocar ningún archivo.
    pub fn terminar(self) {
        self.jaula.terminar();
    }
}
