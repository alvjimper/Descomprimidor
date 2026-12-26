//! Sonido: decodifica con Media Foundation y lo envía a la salida de Windows (WASAPI),
//! todo dentro de la jaula y en su propio hilo.
use crate::flujo::Flujo;
use crate::video::{abrir_lector, duracion, ir_a};
use protocolo::{Audio, Respuesta};
use std::collections::VecDeque;
use std::fs::File;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::Result;

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

pub enum Mando {
    Reproducir,
    Pausar,
    Ir(u64),
    Volumen(f32),
}

#[derive(Default, Clone, Copy)]
struct Estado {
    posicion_ms: u64,
    reproduciendo: bool,
    fin: bool,
    /// Órdenes ya aplicadas.
    hechas: u64,
}

pub struct Sonido {
    mandos: Sender<Mando>,
    estado: Arc<Mutex<Estado>>,
    enviadas: u64,
    pub duracion_ms: u64,
}

fn bloquear(e: &Mutex<Estado>) -> MutexGuard<'_, Estado> {
    e.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hay pista de audio, pero no se puede oír, o no la hay.
pub fn abrir(archivo: File) -> std::result::Result<Sonido, Audio> {
    let (tx, mandos) = channel();
    let (listo, espera) = sync_channel(1);
    let estado = Arc::new(Mutex::new(Estado::default()));
    let copia = estado.clone();
    std::thread::spawn(move || {
        let mut s = match Salida::nueva(archivo) {
            Ok(s) => {
                let _ = listo.send(Ok(s.duracion_ms));
                s
            }
            Err(a) => {
                let _ = listo.send(Err(a));
                return;
            }
        };
        s.bucle(&mandos, &copia);
        // Si la salida desaparece a mitad, se queda en pausa.
        bloquear(&copia).reproduciendo = false;
    });
    let duracion_ms = espera.recv().unwrap_or(Err(Audio::No))?;
    Ok(Sonido {
        mandos: tx,
        estado,
        enviadas: 0,
        duracion_ms,
    })
}

impl Sonido {
    pub fn mandar(&mut self, m: Mando) {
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
    }
    pub fn estado(&self) -> Respuesta {
        let e = *bloquear(&self.estado);
        Respuesta::Estado {
            posicion_ms: e.posicion_ms,
            reproduciendo: e.reproduciendo,
            fin: e.fin,
        }
    }
}

struct Salida {
    lector: IMFSourceReader,
    cliente: IAudioClient,
    envio: IAudioRenderClient,
    canales: usize,
    ritmo: u64,
    capacidad: u32,
    duracion_ms: u64,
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
    fn nueva(archivo: File) -> std::result::Result<Self, Audio> {
        // SAFETY: llamadas COM normales; todas las interfaces viven y mueren en este
        // hilo. `formato` lo reserva Windows y se libera tras su último uso.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|_| Audio::SinSalida)?;
            let lector = abrir_lector(Flujo::nuevo(archivo)).map_err(|_| Audio::No)?;
            // Sin pista de audio, esta llamada falla.
            lector.GetNativeMediaType(AUDIO, 0).map_err(|_| Audio::No)?;
            let preparar = || -> Result<()> {
                lector.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                lector.SetStreamSelection(AUDIO, true)?;
                let tipo = MFCreateMediaType()?;
                tipo.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                tipo.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                lector.SetCurrentMediaType(AUDIO, None, &tipo)
            };
            preparar().map_err(|_| Audio::FaltaCodec)?;
            let duracion_ms = duracion(&lector);
            let salida = || -> Result<Self> {
                let lista: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let cliente: IAudioClient = lista
                    .GetDefaultAudioEndpoint(eRender, eMultimedia)?
                    .Activate(CLSCTX_ALL, None)?;
                let tipo = lector.GetCurrentMediaType(AUDIO)?;
                let mut formato = std::ptr::null_mut();
                MFCreateWaveFormatExFromMFMediaType(&tipo, &mut formato, None, 0)?;
                let (canales, ritmo) = ((*formato).nChannels, (*formato).nSamplesPerSec);
                let r = cliente.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    2_000_000, // 200 ms
                    0,
                    formato,
                    None,
                );
                CoTaskMemFree(Some(formato.cast_const().cast()));
                r?;
                if canales == 0 || ritmo == 0 {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                Ok(Self {
                    envio: cliente.GetService()?,
                    capacidad: cliente.GetBufferSize()?,
                    cliente,
                    lector: lector.clone(),
                    canales: canales.into(),
                    ritmo: ritmo.into(),
                    duracion_ms,
                    pendiente: VecDeque::new(),
                    agotado: false,
                    base_ms: 0,
                    enviados: 0,
                    buscar_ms: None,
                    volumen: 1.0,
                })
            };
            salida().map_err(|_| Audio::SinSalida)
        }
    }

    fn bucle(&mut self, mandos: &Receiver<Mando>, estado: &Mutex<Estado>) {
        let (mut suena, mut hechas) = (false, 0);
        loop {
            let espera = Duration::from_millis(if suena { 10 } else { 1000 });
            let r = match mandos.recv_timeout(espera) {
                Ok(m) => {
                    hechas += 1;
                    self.aplicar(m, &mut suena)
                }
                Err(RecvTimeoutError::Timeout) => Ok(()),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let vacio = match r.and_then(|()| if suena { self.llenar() } else { Ok(false) }) {
                Ok(v) => v,
                Err(_) => {
                    // Las órdenes que sigan llegando no se aplicarán: que nadie las espere.
                    bloquear(estado).hechas = u64::MAX;
                    return;
                }
            };
            if vacio {
                suena = false;
                // SAFETY: cliente vivo, del mismo hilo.
                let _ = unsafe { self.cliente.Stop() };
            }
            let posicion_ms = self.posicion();
            let mut e = bloquear(estado);
            e.fin = (e.fin || vacio) && !suena && self.agotado;
            (e.posicion_ms, e.reproduciendo, e.hechas) = (posicion_ms, suena, hechas);
        }
    }

    /// Lo que ya se ha oído: lo enviado menos lo que sigue en cola.
    fn posicion(&self) -> u64 {
        // SAFETY: cliente vivo, del mismo hilo.
        let cola = unsafe { self.cliente.GetCurrentPadding() }.unwrap_or(0);
        self.buscar_ms.unwrap_or(self.base_ms)
            + self.enviados.saturating_sub(cola.into()) * 1000 / self.ritmo
    }

    fn aplicar(&mut self, m: Mando, suena: &mut bool) -> Result<()> {
        // SAFETY: cliente y lector vivos, del mismo hilo.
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

    fn saltar(&mut self, ms: u64) -> Result<()> {
        // SAFETY: cliente detenido y vivo, del mismo hilo.
        unsafe { self.cliente.Reset()? };
        ir_a(&self.lector, ms)?;
        self.pendiente.clear();
        self.agotado = false;
        (self.enviados, self.base_ms, self.buscar_ms) = (0, ms, Some(ms));
        Ok(())
    }

    /// Rellena la cola de Windows. `true` cuando ya ha sonado todo.
    fn llenar(&mut self) -> Result<bool> {
        // SAFETY: `GetBuffer` da sitio para `n` cuadros de `canales` números de 32 bits,
        // el formato con que se inició el cliente; se escribe solo ahí y se libera.
        unsafe {
            let cola = self.cliente.GetCurrentPadding()?;
            let libres = self.capacidad.saturating_sub(cola) as usize;
            while !self.agotado && self.pendiente.len() < libres * self.canales {
                self.decodificar()?;
            }
            let n = libres.min(self.pendiente.len() / self.canales);
            if n > 0 {
                let destino = self.envio.GetBuffer(n as u32)?.cast::<f32>();
                for (i, v) in self.pendiente.drain(..n * self.canales).enumerate() {
                    let v = if v.is_finite() {
                        v.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    };
                    destino.add(i).write(v * self.volumen);
                }
                self.envio.ReleaseBuffer(n as u32, 0)?;
                self.enviados += n as u64;
            }
            Ok(self.agotado && self.pendiente.len() < self.canales && cola == 0 && n == 0)
        }
    }

    fn decodificar(&mut self) -> Result<()> {
        let (mut avisos, mut tiempo, mut muestra) = (0u32, 0i64, None);
        // SAFETY: punteros de salida válidos. Entre Lock y Unlock el búfer tiene `largo`
        // bytes legibles; se copian sin suponer alineación.
        unsafe {
            self.lector.ReadSample(
                AUDIO,
                0,
                None,
                Some(&mut avisos),
                Some(&mut tiempo),
                Some(&mut muestra),
            )?;
            let fin = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32
                | MF_SOURCE_READERF_ERROR.0 as u32
                // Un cambio de formato a mitad no se admite: se corta ahí.
                | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32;
            if avisos & fin != 0 {
                self.agotado = true;
                return Ok(());
            }
            let Some(muestra) = muestra else {
                return Ok(());
            };
            let bufer = muestra.ConvertToContiguousBuffer()?;
            let (mut datos, mut largo) = (std::ptr::null_mut(), 0u32);
            bufer.Lock(&mut datos, None, Some(&mut largo))?;
            if !datos.is_null() {
                let bytes = std::slice::from_raw_parts(datos.cast_const(), largo as usize);
                let mut quitar = 0;
                if let Some(ms) = self.buscar_ms {
                    let de = (tiempo.max(0) / 10_000) as u64;
                    let cuadros = largo as u64 / (4 * self.canales as u64);
                    let antes = ms.saturating_sub(de).saturating_mul(self.ritmo) / 1000;
                    quitar = antes.min(cuadros) as usize * self.canales * 4;
                    if antes < cuadros {
                        self.base_ms = ms.max(de);
                        self.buscar_ms = None;
                    }
                }
                self.pendiente.extend(
                    bytes[quitar..]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b)),
                );
            }
            bufer.Unlock()
        }
    }
}
