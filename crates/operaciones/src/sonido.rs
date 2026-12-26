//! Sonido: un visor aislado lo descomprime y aquí solo se envía a Windows. De la jaula llegan
//! números sueltos, siempre dos canales a 48 000 Hz, que se comprueban uno a uno.
use crate::vista::{ErrorVista, EstadoMedios, Resultado, Visor};
use protocolo::{CANALES, Fallo, Motor, Orden, RITMO, Respuesta};
use std::collections::VecDeque;
use std::fs::File;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::Result as Win;

/// `WAVE_FORMAT_IEEE_FLOAT`.
const DECIMALES: u16 = 3;
const PASO: usize = 4 * CANALES;
const ESPERA: Duration = Duration::from_secs(10);

pub enum Mando {
    Reproducir,
    Pausar,
    Ir(u64),
    Volumen(f32),
}

struct Estado {
    ahora: EstadoMedios,
    /// Órdenes ya aplicadas.
    hechas: u64,
    /// El visor cayó o respondió algo sin sentido.
    caido: Option<&'static str>,
}

pub struct Sonido {
    mandos: Sender<Mando>,
    estado: Arc<Mutex<Estado>>,
    enviadas: u64,
}

fn bloquear(e: &Mutex<Estado>) -> MutexGuard<'_, Estado> {
    e.lock().unwrap_or_else(|e| e.into_inner())
}

impl Sonido {
    pub fn abrir(archivo: &File) -> Resultado<Self> {
        let (visor, _) = Visor::abrir(archivo, Motor::Sonido, None)?;
        let (tx, mandos) = channel();
        let (listo, espera) = sync_channel(1);
        let estado = Arc::new(Mutex::new(Estado {
            ahora: EstadoMedios::default(),
            hechas: 0,
            caido: None,
        }));
        let copia = estado.clone();
        std::thread::spawn(move || {
            let mut s = match Salida::nueva(visor) {
                Ok(s) => s,
                Err(_) => return,
            };
            let _ = listo.send(());
            let fin = s.bucle(&mandos, &copia);
            let mut e = bloquear(&copia);
            // Las órdenes que sigan llegando no se aplicarán: que nadie las espere. Si solo
            // desapareció la salida de sonido, se queda en pausa.
            (e.hechas, e.ahora.reproduciendo) = (u64::MAX, false);
            if let Err(Parada::Visor(ErrorVista::Caido(q))) = fin {
                e.caido = Some(q);
            }
        });
        espera
            .recv()
            .map_err(|_| ErrorVista::Fallo(Fallo::SinSalidaDeAudio))?;
        Ok(Self {
            mandos: tx,
            estado,
            enviadas: 0,
        })
    }

    pub fn mandar(&mut self, m: Mando) -> Resultado<EstadoMedios> {
        if self.mandos.send(m).is_ok() {
            self.enviadas += 1;
        }
        // Se espera a que se aplique, para que la respuesta sea la posición nueva.
        for _ in 0..200 {
            if bloquear(&self.estado).hechas >= self.enviadas {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.estado()
    }

    pub fn estado(&self) -> Resultado<EstadoMedios> {
        let e = bloquear(&self.estado);
        e.caido.map_or(Ok(e.ahora), |q| Err(ErrorVista::Caido(q)))
    }
}

/// Por qué deja de sonar.
enum Parada {
    Windows,
    Visor(ErrorVista),
}
impl From<windows::core::Error> for Parada {
    fn from(_: windows::core::Error) -> Self {
        Self::Windows
    }
}
type Paso<T = ()> = Result<T, Parada>;

struct Salida {
    visor: Visor,
    cliente: IAudioClient,
    envio: IAudioRenderClient,
    capacidad: u32,
    pendiente: VecDeque<f32>,
    agotado: bool,
    /// Momento del archivo que corresponde a la primera muestra enviada.
    base_ms: u64,
    enviados: u64,
    /// Tras un salto, momento exacto pedido: lo anterior se descarta.
    buscar_ms: Option<u64>,
    volumen: f32,
}

impl Salida {
    fn nueva(visor: Visor) -> Win<Self> {
        let formato = WAVEFORMATEX {
            wFormatTag: DECIMALES,
            nChannels: CANALES as u16,
            nSamplesPerSec: RITMO,
            nAvgBytesPerSec: RITMO * PASO as u32,
            nBlockAlign: PASO as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: llamadas COM normales; todas las interfaces viven y mueren en este hilo, y
        // `formato` vive durante la llamada que lo usa.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let lista: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let cliente: IAudioClient = lista
                .GetDefaultAudioEndpoint(eRender, eMultimedia)?
                .Activate(CLSCTX_INPROC_SERVER, None)?;
            cliente.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000, // 200 ms
                0,
                &formato,
                None,
            )?;
            Ok(Self {
                envio: cliente.GetService()?,
                capacidad: cliente.GetBufferSize()?,
                cliente,
                visor,
                pendiente: VecDeque::new(),
                agotado: false,
                base_ms: 0,
                enviados: 0,
                buscar_ms: None,
                volumen: 1.0,
            })
        }
    }

    fn bucle(&mut self, mandos: &Receiver<Mando>, estado: &Mutex<Estado>) -> Paso {
        let (mut suena, mut hechas) = (false, 0);
        loop {
            let espera = Duration::from_millis(if suena { 10 } else { 1000 });
            match mandos.recv_timeout(espera) {
                Ok(m) => {
                    hechas += 1;
                    self.aplicar(m, &mut suena)?;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            let vacio = suena && self.llenar()?;
            if vacio {
                suena = false;
                // SAFETY: cliente vivo, del mismo hilo.
                let _ = unsafe { self.cliente.Stop() };
            }
            let posicion_ms = self.posicion();
            let mut e = bloquear(estado);
            e.hechas = hechas;
            e.ahora = EstadoMedios {
                posicion_ms,
                reproduciendo: suena,
                fin: (e.ahora.fin || vacio) && !suena && self.agotado,
            };
        }
    }

    /// Lo que ya se ha oído: lo enviado menos lo que sigue en cola.
    fn posicion(&self) -> u64 {
        // SAFETY: cliente vivo, del mismo hilo.
        let cola = unsafe { self.cliente.GetCurrentPadding() }.unwrap_or(0);
        self.buscar_ms.unwrap_or(self.base_ms)
            + self.enviados.saturating_sub(cola.into()) * 1000 / u64::from(RITMO)
    }

    fn aplicar(&mut self, m: Mando, suena: &mut bool) -> Paso {
        // SAFETY: cliente vivo, del mismo hilo.
        unsafe {
            match m {
                Mando::Reproducir if !*suena => {
                    if self.agotado && self.pendiente.is_empty() {
                        self.saltar(0)?;
                    }
                    self.llenar()?;
                    self.cliente.Start()?;
                    *suena = true;
                }
                Mando::Pausar if *suena => {
                    self.cliente.Stop()?;
                    *suena = false;
                }
                Mando::Ir(ms) => {
                    if *suena {
                        self.cliente.Stop()?;
                    }
                    self.saltar(ms)?;
                    if *suena {
                        self.llenar()?;
                        self.cliente.Start()?;
                    }
                }
                Mando::Volumen(v) => self.volumen = v,
                _ => {}
            }
        }
        Ok(())
    }

    fn saltar(&mut self, ms: u64) -> Paso {
        // SAFETY: cliente detenido y vivo, del mismo hilo.
        unsafe { self.cliente.Reset()? };
        self.pendiente.clear();
        (self.enviados, self.base_ms, self.buscar_ms) = (0, ms, Some(ms));
        // Si el archivo no deja saltar, ese sonido se da por acabado.
        self.agotado = self.pedir(&Orden::Ir { ms })?.is_none();
        Ok(())
    }

    /// `None` si el archivo ya no da más, por haberse acabado o por estar dañado.
    fn pedir(&mut self, o: &Orden) -> Paso<Option<Respuesta>> {
        match self.visor.pedir(o) {
            Ok(Respuesta::Fin) | Err(ErrorVista::Fallo(_)) => Ok(None),
            Ok(r) => Ok(Some(r)),
            Err(e) => Err(Parada::Visor(e)),
        }
    }

    /// Rellena la cola de Windows. `true` cuando ya ha sonado todo.
    fn llenar(&mut self) -> Paso<bool> {
        // SAFETY: cliente vivo, del mismo hilo.
        let cola = unsafe { self.cliente.GetCurrentPadding()? };
        let libres = self.capacidad.saturating_sub(cola) as usize;
        // Un visor atacado podría hacer esperar para siempre con sonido anterior al pedido.
        let limite = Instant::now() + ESPERA;
        while !self.agotado && self.pendiente.len() < libres * CANALES {
            self.recibir()?;
            self.agotado |= Instant::now() > limite;
        }
        let n = libres.min(self.pendiente.len() / CANALES);
        if n > 0 {
            // SAFETY: `GetBuffer` da sitio para `n` cuadros de `CANALES` números de 32 bits, el
            // formato con que se inició el cliente; se escribe solo ahí y se libera.
            unsafe {
                let destino = self.envio.GetBuffer(n as u32)?.cast::<f32>();
                for (i, v) in self.pendiente.drain(..n * CANALES).enumerate() {
                    destino.add(i).write(v * self.volumen);
                }
                self.envio.ReleaseBuffer(n as u32, 0)?;
            }
            self.enviados += n as u64;
        }
        Ok(self.agotado && self.pendiente.len() < CANALES && cola == 0 && n == 0)
    }

    fn recibir(&mut self) -> Paso {
        let Some(r) = self.pedir(&Orden::Sonido)? else {
            self.agotado = true;
            return Ok(());
        };
        let Respuesta::Sonido { cuadros, tiempo_ms } = r else {
            return Err(Parada::Visor(self.visor.rara()));
        };
        // Un visor atacado podría contestar «nada» sin parar.
        let bytes = (cuadros as usize).checked_mul(PASO).filter(|b| *b > 0);
        let Some(datos) = bytes.and_then(|b| self.visor.memoria.copiar(b)) else {
            return Err(Parada::Visor(self.visor.rara()));
        };
        let mut quitar = 0;
        if let Some(ms) = self.buscar_ms {
            let antes = ms.saturating_sub(tiempo_ms).saturating_mul(RITMO.into()) / 1000;
            quitar = antes.min(cuadros.into()) as usize * PASO;
            if antes < cuadros.into() {
                self.base_ms = ms.max(tiempo_ms);
                self.buscar_ms = None;
            }
        }
        self.pendiente.extend(
            datos[quitar..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| muestra(*b)),
        );
        Ok(())
    }
}

/// Lo que no sea un sonido posible se convierte en silencio.
fn muestra(b: [u8; 4]) -> f32 {
    let v = f32::from_le_bytes(b);
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn muestras_imposibles() {
        for (v, esperado) in [
            (0.5, 0.5),
            (9.0, 1.0),
            (f32::NEG_INFINITY, 0.0),
            (f32::NAN, 0.0),
        ] {
            assert_eq!(muestra(f32::to_le_bytes(v)), esperado);
        }
    }
}
