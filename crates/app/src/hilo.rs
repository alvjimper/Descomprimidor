//! Hilo que atiende a un visor aislado, para que un archivo lento no congele la ventana.
use eframe::egui::{ColorImage, Context};
use operaciones::{Audio, Boveda, ErrorOp, ErrorVista, Imagen, Medios, Secreto, Vista, Zona};
use politica::Tipo;
use protocolo::Fallo;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub enum Pide {
    Pagina { n: u32, ancho: u32, alto: u32 },
    Buscar(String),
    Leer,
    Reproducir,
    Pausar,
    Ir(u64),
    Volumen(u8),
}
pub enum Da {
    Listo {
        tipo: Tipo,
        paginas: u32,
        medios: Option<Medios>,
    },
    Pagina(u32, ColorImage),
    Cuadro(ColorImage),
    Posicion {
        ms: u64,
        reproduciendo: bool,
    },
    Texto {
        texto: String,
        mas: bool,
    },
    Hallazgo(u32, Vec<Zona>),
    BusquedaFin,
    /// Algo no salió, pero el visor sigue.
    Aviso(String),
    /// Es un PDF con contraseña. `true` si la que se dio no vale.
    Clave(bool),
    /// El visor ya no existe.
    Cerrado(String),
}

pub struct Hilo {
    pub pide: Sender<Pide>,
    pub da: Receiver<Da>,
    hilo: JoinHandle<()>,
}
impl Hilo {
    pub fn nuevo(
        ctx: &Context,
        boveda: Arc<Mutex<Boveda>>,
        id: String,
        volumen: u8,
        clave: Option<Secreto>,
    ) -> Self {
        let (pide, rx) = channel();
        // Con poco margen, un vídeo no acumula imágenes sin enseñar.
        let (tx, da) = sync_channel(3);
        let ctx = ctx.clone();
        let hilo = std::thread::spawn(move || {
            let vista = boveda
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ver(&id, clave);
            let s = Salida { tx, ctx };
            let fin = match vista {
                Ok(v) => atender(v, &rx, &s, volumen),
                Err(ErrorOp::Visor(ErrorVista::Fallo(
                    f @ (Fallo::ConClave | Fallo::ClaveIncorrecta),
                ))) => s.da(Da::Clave(f == Fallo::ClaveIncorrecta)),
                Err(e) => Err(Fin::Error(e.to_string())),
            };
            if let Err(Fin::Error(e)) = fin {
                let _ = s.da(Da::Cerrado(e));
            }
        });
        Self { pide, da, hilo }
    }

    /// Cierra el visor y espera a que suelte el archivo.
    pub fn cerrar(self) {
        drop((self.pide, self.da));
        let _ = self.hilo.join();
    }
}

enum Fin {
    /// La ventana ya no quiere nada de este visor.
    Cierre,
    Error(String),
}
type Paso<T = ()> = Result<T, Fin>;

struct Salida {
    tx: SyncSender<Da>,
    ctx: Context,
}
impl Salida {
    fn da(&self, d: Da) -> Paso {
        self.tx.send(d).map_err(|_| Fin::Cierre)?;
        self.ctx.request_repaint();
        Ok(())
    }
    /// Un fallo del archivo se enseña y se sigue; si cae el visor, se acaba.
    fn o_aviso<T>(&self, r: Result<T, ErrorVista>) -> Paso<Option<T>> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(e @ ErrorVista::Fallo(_)) => {
                self.da(Da::Aviso(e.to_string()))?;
                Ok(None)
            }
            Err(e) => Err(Fin::Error(ErrorOp::Visor(e).to_string())),
        }
    }
}

fn a_color(i: Imagen) -> ColorImage {
    ColorImage::from_rgba_premultiplied([i.ancho as usize, i.alto as usize], &i.rgba)
}

/// Reloj propio, puesto en hora con el sonido cuando lo hay.
struct Reloj {
    ms: u64,
    desde: Instant,
    corre: bool,
}
impl Reloj {
    fn ahora(&self) -> u64 {
        let mas = if self.corre {
            self.desde.elapsed().as_millis() as u64
        } else {
            0
        };
        self.ms + mas
    }
    fn poner(&mut self, ms: u64, corre: bool) {
        (self.ms, self.desde, self.corre) = (ms, Instant::now(), corre);
    }
}

fn atender(mut v: Vista, rx: &Receiver<Pide>, s: &Salida, volumen: u8) -> Paso {
    s.da(Da::Listo {
        tipo: v.tipo,
        paginas: v.paginas,
        medios: v.medios,
    })?;
    if let Some(m) = v.medios {
        return medios(&mut v, m, rx, s, volumen);
    }
    let mut leido = Some(0);
    let mut busqueda: Option<(String, u32)> = None;
    loop {
        let mut ordenes = Vec::new();
        if busqueda.is_none() {
            ordenes.push(rx.recv().map_err(|_| Fin::Cierre)?);
        }
        ordenes.extend(rx.try_iter());
        // De varias páginas pedidas seguidas solo interesa la última.
        let ultima = ordenes
            .iter()
            .rposition(|o| matches!(o, Pide::Pagina { .. }));
        for (i, o) in ordenes.into_iter().enumerate() {
            match o {
                Pide::Pagina { n, ancho, alto } if Some(i) == ultima => {
                    if let Some(im) = s.o_aviso(v.pagina(n, ancho, alto))? {
                        s.da(Da::Pagina(n, a_color(im)))?;
                    }
                }
                Pide::Buscar(t) => busqueda = Some((t, 0)),
                Pide::Leer => {
                    if let Some(desde) = leido
                        && let Some(t) = s.o_aviso(v.leer(desde))?
                    {
                        leido = t.siguiente;
                        s.da(Da::Texto {
                            texto: t.texto,
                            mas: leido.is_some(),
                        })?;
                    }
                }
                _ => {}
            }
        }
        if let Some((t, n)) = busqueda.take() {
            if n >= v.paginas {
                s.da(Da::BusquedaFin)?;
                continue;
            }
            // Una página dañada no impide buscar en las demás.
            match v.buscar(n, &t) {
                Ok(z) if !z.is_empty() => s.da(Da::Hallazgo(n, z))?,
                Ok(_) | Err(ErrorVista::Fallo(_)) => {}
                Err(e) => return Err(Fin::Error(e.to_string())),
            }
            busqueda = Some((t, n + 1));
        }
    }
}

fn medios(v: &mut Vista, m: Medios, rx: &Receiver<Pide>, s: &Salida, volumen: u8) -> Paso {
    let sonido = m.audio == Audio::Si;
    let animacion = matches!(v.tipo, Tipo::Gif | Tipo::Webp | Tipo::Png);
    let mut reloj = Reloj {
        ms: 0,
        desde: Instant::now(),
        corre: false,
    };
    let mut pendiente: Option<Imagen> = None;
    let (mut sin_mas, mut un_cuadro) = (!m.video, false);
    let mut acabado = false;
    let mut enviado = Instant::now();
    if sonido {
        s.o_aviso(v.volumen(volumen))?;
    }
    let mut ordenes = vec![Pide::Reproducir];
    loop {
        for o in ordenes.drain(..) {
            match o {
                Pide::Reproducir | Pide::Ir(_) => {
                    let ir = match o {
                        Pide::Ir(ms) => Some(ms),
                        // Reproducir al final vuelve al principio.
                        _ if acabado => Some(0),
                        _ => None,
                    };
                    let sigue = reloj.corre || matches!(o, Pide::Reproducir);
                    let mut ms = reloj.ahora();
                    if let Some(a) = ir {
                        let a = a.min(m.duracion_ms.max(1));
                        if !animacion && let Some(e) = s.o_aviso(v.ir(a))? {
                            ms = if sonido { e.posicion_ms } else { a };
                        } else if animacion {
                            ms = 0;
                        }
                        (pendiente, acabado) = (None, false);
                        sin_mas = !m.video;
                        un_cuadro = !sigue;
                    }
                    if sigue && sonido {
                        s.o_aviso(v.reproducir())?;
                    }
                    reloj.poner(ms, sigue);
                }
                Pide::Pausar => {
                    let ms = if sonido {
                        s.o_aviso(v.pausar())?
                            .map_or(reloj.ahora(), |e| e.posicion_ms)
                    } else {
                        reloj.ahora()
                    };
                    reloj.poner(ms, false);
                }
                Pide::Volumen(n) if sonido => {
                    s.o_aviso(v.volumen(n))?;
                }
                _ => {}
            }
            s.da(Da::Posicion {
                ms: reloj.ahora(),
                reproduciendo: reloj.corre,
            })?;
        }

        let mut espera = Duration::from_millis(100);
        if reloj.corre {
            let mut fin_sonido = !sonido;
            if sonido && let Some(e) = s.o_aviso(v.estado())? {
                fin_sonido = e.fin;
                // Si el sonido acaba antes que el vídeo, sigue el reloj propio.
                if !e.fin {
                    reloj.poner(e.posicion_ms, true);
                }
            }
            if pendiente.is_none() && !sin_mas {
                pendiente = s.o_aviso(v.fotograma())?.flatten();
                if pendiente.is_none() {
                    if animacion {
                        reloj.poner(0, true);
                        // La última imagen también debe durar algo.
                        espera = Duration::from_millis(100);
                    } else {
                        sin_mas = true;
                    }
                }
            }
            if let Some(i) = &pendiente {
                let falta = i.tiempo_ms.saturating_sub(reloj.ahora());
                if falta == 0 {
                    let i = pendiente.take();
                    // Con retraso se saltan imágenes, pero sin quedarse nunca parado.
                    if let Some(i) = i
                        && (reloj.ahora() < i.tiempo_ms + 100
                            || enviado.elapsed() > Duration::from_millis(250))
                    {
                        s.da(Da::Cuadro(a_color(i)))?;
                        enviado = Instant::now();
                    }
                    espera = Duration::ZERO;
                } else {
                    espera = Duration::from_millis(falta.min(100));
                }
            }
            if sin_mas && fin_sonido {
                acabado = true;
                reloj.poner(m.duracion_ms.max(reloj.ahora()), false);
            }
            s.da(Da::Posicion {
                ms: reloj.ahora(),
                reproduciendo: reloj.corre,
            })?;
        } else if std::mem::take(&mut un_cuadro)
            && !sin_mas
            && let Some(Some(i)) = s.o_aviso(v.fotograma())?
        {
            s.da(Da::Cuadro(a_color(i)))?;
        }

        if reloj.corre {
            match rx.recv_timeout(espera) {
                Ok(o) => ordenes.push(o),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Fin::Cierre),
            }
        } else {
            ordenes.push(rx.recv().map_err(|_| Fin::Cierre)?);
        }
        ordenes.extend(rx.try_iter());
        // Al arrastrar la barra llegan muchos saltos seguidos: basta el último.
        if let Some(u) = ordenes.iter().rposition(|o| matches!(o, Pide::Ir(_))) {
            let mut i = 0;
            ordenes.retain(|o| {
                i += 1;
                i > u || !matches!(o, Pide::Ir(_))
            });
        }
    }
}
