//! Trabajos repetidos sobre muchos archivos, entre varios hilos.
use crate::{ErrorOp, Resultado};
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

const HILOS: usize = 8;

/// Hace `f(0)`, `f(1)`... y devuelve los resultados en orden, o el primer fallo.
pub fn repartir<T: Send>(
    n: usize,
    cancelar: Option<&AtomicBool>,
    f: impl Fn(usize) -> Resultado<T> + Sync,
) -> Resultado<Vec<T>> {
    let (turno, parar) = (AtomicUsize::new(0), AtomicBool::new(false));
    let hechos = Mutex::new(Vec::with_capacity(n));
    let hacer = || {
        while !parar.load(Ordering::Relaxed) {
            let i = turno.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                break;
            }
            let r = if cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                Err(ErrorOp::Cancelado)
            } else {
                f(i)
            };
            if r.is_err() {
                parar.store(true, Ordering::Relaxed);
            }
            hechos
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((i, r));
        }
    };
    std::thread::scope(|s| {
        for _ in 0..HILOS.min(n) {
            s.spawn(hacer);
        }
    });
    let mut v = hechos.into_inner().unwrap_or_else(PoisonError::into_inner);
    v.sort_unstable_by_key(|(i, _)| *i);
    v.into_iter().map(|(_, r)| r).collect()
}

/// Cierra archivos en otros hilos: al cerrar el último acceso, el antivirus los revisa.
/// Al soltarlo, espera a que todos estén cerrados.
pub struct Cerradores {
    tx: Option<Sender<File>>,
    hilos: Vec<JoinHandle<()>>,
}

impl Cerradores {
    pub fn nuevos() -> Self {
        let (tx, rx) = channel::<File>();
        let rx = Arc::new(Mutex::new(rx));
        let hilos = (0..HILOS / 2)
            .map(|_| {
                let rx = rx.clone();
                std::thread::spawn(move || {
                    loop {
                        let a = rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        match a {
                            Ok(a) => drop(a),
                            Err(_) => break,
                        }
                    }
                })
            })
            .collect();
        Self {
            tx: Some(tx),
            hilos,
        }
    }
    pub fn cerrar(&self, a: File) {
        if let Some(tx) = &self.tx {
            // Si fallara, el propio error lleva el archivo y se cierra aquí.
            let _ = tx.send(a);
        }
    }
}

impl Drop for Cerradores {
    fn drop(&mut self) {
        self.tx = None;
        for h in self.hilos.drain(..) {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn reparte_en_orden_y_para_al_fallar() {
        let v = repartir(1000, None, |i| Ok(i * 2)).unwrap();
        assert!(v.iter().enumerate().all(|(i, x)| *x == i * 2) && v.len() == 1000);
        let r = repartir(1000, None, |i| {
            if i == 500 {
                Err(ErrorOp::Limite)
            } else {
                Ok(())
            }
        });
        assert!(matches!(r, Err(ErrorOp::Limite)));
        let ya = AtomicBool::new(true);
        let r = repartir(3, Some(&ya), |_| Ok(()));
        assert!(matches!(r, Err(ErrorOp::Cancelado)));
        assert!(repartir(0, None, |_| Ok(())).unwrap().is_empty());
    }
}
