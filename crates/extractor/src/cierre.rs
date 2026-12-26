//! Escribir y cerrar cada archivo cuesta, sobre todo porque el antivirus lo revisa al
//! cerrarlo. Lo hacen unos hilos aparte para no frenar al que descomprime.
use crate::*;
use std::sync::mpsc::SyncSender;
use std::thread::JoinHandle;

const HILOS: usize = 6;

struct Cierre {
    t: Trabajo,
    /// Lo que falta por escribir. Nunca pasa de un `BLOQUE`.
    datos: Vec<u8>,
    /// Bytes del archivo entero.
    bytes: u64,
}

pub struct Cierres {
    tx: SyncSender<Cierre>,
    hilos: Vec<JoinHandle<()>>,
}

impl Cierres {
    pub fn nuevos(salida: &Arc<Salida>) -> Self {
        let (tx, rx) = sync_channel::<Cierre>(64);
        let rx = Arc::new(Mutex::new(rx));
        let hilos = (0..HILOS)
            .map(|_| {
                let (rx, salida) = (rx.clone(), salida.clone());
                std::thread::spawn(move || {
                    loop {
                        let c = rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok(mut c) = c else { break };
                        let r = c.t.destino.write_all(&c.datos);
                        let indice = c.t.indice;
                        // Se cierra antes de avisar: el principal va a comprobarlo.
                        drop(c.t);
                        let r = r.map(|()| c.bytes).map_err(|_| FalloExtractor::Escritura);
                        if !contar(&salida, indice, r) {
                            salir(1);
                        }
                    }
                })
            })
            .collect();
        Self { tx, hilos }
    }

    /// Escribe lo que falte, cierra y avisa de que está hecho.
    pub fn cerrar(&self, t: Trabajo, datos: Vec<u8>, bytes: u64) {
        // Los hilos solo acaban cuando se cierra el canal.
        let _ = self.tx.send(Cierre { t, datos, bytes });
    }

    /// Copia un archivo. Los pequeños se leen enteros antes de escribir nada.
    pub fn copiar(
        &self,
        origen: &mut (impl Read + ?Sized),
        mut t: Trabajo,
        esperados: Option<u64>,
        c: &Contador,
        salida: &Salida,
        bloque: &mut [u8],
    ) -> Resultado<()> {
        let mut n = 0;
        while n < bloque.len() {
            match origen.read(&mut bloque[n..]) {
                Ok(0) => break,
                Ok(m) => n += m,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(FalloExtractor::Danado),
            }
        }
        c.sumar(n as u64)?;
        let entero = n < bloque.len();
        let (datos, bytes) = if entero {
            salida.anotar(&Novedad::Avance { bytes: n as u64 }, false);
            (bloque[..n].to_vec(), n as u64)
        } else {
            t.destino
                .write_all(bloque)
                .map_err(|_| FalloExtractor::Escritura)?;
            let resto = copiar(origen, &mut t.destino, c, salida, bloque)?;
            salida.anotar(&Novedad::Avance { bytes: n as u64 }, false);
            (Vec::new(), n as u64 + resto)
        };
        if esperados.is_some_and(|e| e != bytes) {
            return Err(FalloExtractor::Danado);
        }
        self.cerrar(t, datos, bytes);
        Ok(())
    }

    pub fn terminar(self) {
        drop(self.tx);
        for h in self.hilos {
            let _ = h.join();
        }
    }
}
