//! Vídeo y audio mediante Media Foundation, decodificado por el procesador (sin tarjeta gráfica).
use crate::audio::{self, Mando};
use crate::color::{Forma, Matriz, pintar, pintar_bgra};
use crate::{Canal, Resultado, accesos::Lienzo, flujo::Flujo};
use protocolo::{Audio, Fallo, Medios, Orden, Respuesta, bytes_imagen};
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, IStream};
use windows::core::{Error, GUID};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const TODO: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

struct Lector {
    lector: IMFSourceReader,
    /// Zona visible: los códecs rellenan los bordes hasta múltiplos de 16.
    forma: Forma,
    /// Si no, viene ya en BGRA.
    nv12: bool,
    /// Con BGRA, la imagen puede venir de abajo arriba.
    del_reves: bool,
    aparte: Vec<u8>,
    /// Tras un salto, se descartan las imágenes anteriores a este momento.
    buscar_ms: Option<u64>,
    /// La siguiente imagen, descomprimida mientras la ventana dibuja la anterior.
    adelantada: Option<Resultado<Leida>>,
}

/// `None` al terminar el vídeo.
type Leida = Option<(IMFSample, u64)>;

fn fallo(tipo: Fallo) -> impl Fn(Error) -> (Fallo, i32) {
    move |e| {
        let tipo = match e.code() {
            MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE => Fallo::FaltaCodec,
            _ => tipo,
        };
        (tipo, e.code().0)
    }
}

pub fn atender(canal: &mut Canal, archivo: File, lienzo: &mut Lienzo) -> Resultado<()> {
    let motor = fallo(Fallo::MotorNoDisponible);
    // SAFETY: inicio normal de COM y Media Foundation, una vez por proceso.
    // MFSTARTUP_LITE evita que Media Foundation prepare la red.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(&motor)?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(&motor)?;
    }
    let copia = archivo
        .try_clone()
        .map_err(|_| (Fallo::ArchivoNoValido, 0))?;
    let (hay_video, hay_audio) = pistas_mkv(&archivo);
    let video = abrir(archivo).map_err(|e| match e.0 {
        Fallo::ArchivoNoValido if hay_video => (Fallo::FaltaCodec, e.1),
        _ => e,
    });
    let mut sonido = audio::abrir(copia).map_err(|a| match a {
        Audio::No if hay_audio => Audio::FaltaCodec,
        a => a,
    });
    // Un archivo con audio y sin vídeo es válido; sin ninguno de los dos, no.
    let falta_codec_video = matches!(video, Err((Fallo::FaltaCodec, _)));
    let audio = match &sonido {
        Ok(_) => Audio::Si,
        Err(a) => *a,
    };
    let mut video = match (video, audio) {
        (Ok(v), _) => Some(v),
        (Err(e), Audio::No) => return Err(e),
        (Err(e), Audio::FaltaCodec) => return Err((Fallo::FaltaCodec, e.1)),
        (Err(_), Audio::SinSalida) => return Err((Fallo::SinSalidaDeAudio, 0)),
        (Err(_), Audio::Si) => None,
    };
    let medios = Medios {
        duracion_ms: match (&video, &sonido) {
            (Some(v), _) => duracion(&v.lector),
            (_, Ok(s)) => s.duracion_ms,
            _ => 0,
        },
        video: video.is_some(),
        falta_codec_video,
        audio,
    };
    let listo = Respuesta::Listo {
        paginas: 1,
        medios: Some(medios),
    };
    if canal.responder(&listo).is_err() {
        return Ok(());
    }
    let error = |(fallo, codigo)| Respuesta::Error { fallo, codigo };
    while let Ok(orden) = canal.orden() {
        let mut salto = Ok(());
        let mando = match orden {
            Orden::Fotograma => {
                let r = match &mut video {
                    Some(v) => v.siguiente(lienzo).unwrap_or_else(error),
                    None => Respuesta::Fin,
                };
                if canal.responder(&r).is_err() {
                    break;
                }
                if let (Some(v), Respuesta::Imagen { .. }) = (&mut video, r) {
                    v.adelantada = Some(v.leer());
                }
                continue;
            }
            Orden::Reproducir => Some(Mando::Reproducir),
            Orden::Pausar => Some(Mando::Pausar),
            Orden::Volumen { por_cien } => Some(Mando::Volumen(f32::from(por_cien) / 100.0)),
            Orden::Ir { ms } => {
                if let Some(v) = &mut video {
                    salto = ir_a(&v.lector, ms).map_err(fallo(Fallo::ArchivoNoValido));
                    (v.buscar_ms, v.adelantada) = (Some(ms), None);
                }
                Some(Mando::Ir(ms))
            }
            Orden::Estado => None,
            _ => break,
        };
        let r = match (salto, &mut sonido) {
            (Err(e), _) => error(e),
            (_, Ok(s)) => {
                if let Some(m) = mando {
                    s.mandar(m);
                }
                s.estado()
            }
            // Sin sonido, el ritmo lo marca el proceso principal.
            _ => Respuesta::Estado {
                posicion_ms: 0,
                reproduciendo: false,
                fin: false,
            },
        };
        if canal.responder(&r).is_err() {
            break;
        }
    }
    Ok(())
}

/// Windows oculta las pistas de MKV y WebM cuyo códec no conoce. Para poder decirlo, se
/// busca si el archivo declara alguna de vídeo («V_...») o de audio («A_...»).
fn pistas_mkv(archivo: &File) -> (bool, bool) {
    let mut d = vec![0; 1 << 20];
    let n = archivo.seek_read(&mut d, 0).unwrap_or(0);
    let d = &d[..n];
    // 0x86 es la etiqueta del códec; le siguen su longitud y su nombre.
    let hay = |letra: u8| {
        d.starts_with(b"\x1A\x45\xDF\xA3")
            && d.windows(4)
                .any(|v| v[0] == 0x86 && v[1] & 0x80 != 0 && v[2] == letra && v[3] == b'_')
    };
    (hay(b'V'), hay(b'A'))
}

pub fn abrir_lector(flujo: IStream) -> windows::core::Result<IMFSourceReader> {
    // SAFETY: llamadas COM normales; cada interfaz la libera su propietario y los
    // punteros de salida son válidos.
    unsafe {
        let mut ajustes = None;
        MFCreateAttributes(&mut ajustes, 3)?;
        let ajustes = ajustes.ok_or_else(|| Error::from(MF_E_INVALIDMEDIATYPE))?;
        for (clave, valor) in [
            (MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1),
            (MF_SOURCE_READER_DISABLE_DXVA, 1),
            (MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 0),
        ] {
            ajustes.SetUINT32(&clave, valor)?;
        }
        let bytes = MFCreateMFByteStreamOnStream(&flujo)?;
        MFCreateSourceReaderFromByteStream(&bytes, &ajustes)
    }
}

/// Cero si el archivo no la dice o si es absurda.
pub fn duracion(lector: &IMFSourceReader) -> u64 {
    const ANO_MS: u64 = 365 * 24 * 3600 * 1000;
    const FUENTE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
    // SAFETY: lector vivo; solo se consulta un atributo.
    let v = unsafe { lector.GetPresentationAttribute(FUENTE, &MF_PD_DURATION) };
    let cien_ns = v.ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0);
    Some(cien_ns / 10_000)
        .filter(|ms| *ms <= ANO_MS)
        .unwrap_or(0)
}

/// Quien llama descarta lo anterior a `ms`. Algunos formatos rechazan saltos válidos
/// (Windows recorta la duración de los FLAC): entonces se vuelve al principio.
pub fn ir_a(lector: &IMFSourceReader, ms: u64) -> windows::core::Result<()> {
    let ir = |ms: u64| {
        let cien_ns = i64::try_from(ms).unwrap_or(i64::MAX).saturating_mul(10_000);
        // SAFETY: lector vivo. El GUID nulo indica que la posición va en unidades de 100 ns.
        unsafe { lector.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(cien_ns)) }
    };
    ir(ms).or_else(|_| ir(0))
}

fn abrir(archivo: File) -> Resultado<Lector> {
    let malo = fallo(Fallo::ArchivoNoValido);
    let lector = abrir_lector(Flujo::nuevo(archivo)).map_err(&malo)?;
    // SAFETY: llamadas COM normales desde el hilo que creó el lector.
    unsafe {
        // Sin pista de vídeo, esta llamada falla.
        lector
            .GetNativeMediaType(VIDEO, 0)
            .map_err(|e| (Fallo::ArchivoNoValido, e.code().0))?;
        lector.SetStreamSelection(TODO, false).map_err(&malo)?;
        lector.SetStreamSelection(VIDEO, true).map_err(&malo)?;
    }
    // NV12 es lo que dan casi todos los códecs. Lo demás lo convierte Windows, más despacio.
    let pedir = |formato: &GUID| -> windows::core::Result<()> {
        // SAFETY: llamadas COM normales desde el hilo que creó el lector.
        unsafe {
            let tipo = MFCreateMediaType()?;
            tipo.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            tipo.SetGUID(&MF_MT_SUBTYPE, formato)?;
            lector.SetCurrentMediaType(VIDEO, None, &tipo)
        }
    };
    let nv12 = pedir(&MFVideoFormat_NV12).is_ok();
    if !nv12 {
        pedir(&MFVideoFormat_RGB32).map_err(&malo)?;
    }
    let mut l = Lector {
        lector,
        forma: Forma {
            paso: 0,
            alto_total: 0,
            x: 0,
            y: 0,
            ancho: 0,
            alto: 0,
            matriz: Matriz::Bt709,
            completo: false,
            giro: 0,
        },
        nv12,
        del_reves: false,
        aparte: Vec::new(),
        buscar_ms: None,
        adelantada: None,
    };
    l.medidas()?;
    Ok(l)
}

impl Lector {
    fn medidas(&mut self) -> Resultado<()> {
        let malo = fallo(Fallo::ArchivoNoValido);
        // SAFETY: lector vivo; solo se consultan atributos.
        unsafe {
            let tipo = self.lector.GetCurrentMediaType(VIDEO).map_err(&malo)?;
            let medidas = tipo.GetUINT64(&MF_MT_FRAME_SIZE).map_err(&malo)?;
            let (ancho, alto) = ((medidas >> 32) as u32, medidas as u32);
            bytes_imagen(ancho, alto, usize::MAX).ok_or((Fallo::ImagenDemasiadoGrande, 0))?;
            // Lo que no se entienda se toma como lo normal en cada tamaño.
            let dato = |t: &IMFMediaType, c: &GUID| t.GetUINT32(c).ok();
            let paso = dato(&tipo, &MF_MT_DEFAULT_STRIDE).map(|p| p as i32);
            let por_punto = if self.nv12 { 1 } else { 4 };
            self.del_reves = paso.is_some_and(|p| p < 0);
            let nativo = self.lector.GetNativeMediaType(VIDEO, 0).map_err(&malo)?;
            let de = |c: &GUID| dato(&tipo, c).or_else(|| dato(&nativo, c));
            // Valores de `MFVideoTransferMatrix`.
            let matriz = match de(&MF_MT_YUV_MATRIX) {
                Some(1) => Matriz::Bt709,
                Some(2) => Matriz::Bt601,
                Some(4 | 5) => Matriz::Bt2020,
                _ if alto >= 720 || ancho >= 1280 => Matriz::Bt709,
                _ => Matriz::Bt601,
            };
            self.forma = Forma {
                paso: paso.map_or(ancho as usize * por_punto, |p| p.unsigned_abs() as usize),
                alto_total: alto as usize,
                x: 0,
                y: 0,
                ancho,
                alto,
                matriz,
                completo: de(&MF_MT_VIDEO_NOMINAL_RANGE) == Some(MFNominalRange_0_255.0 as u32),
                // El móvil graba tumbado y apunta aquí cómo enderezarlo.
                giro: de(&MF_MT_VIDEO_ROTATION)
                    .filter(|g| matches!(g, 90 | 180 | 270))
                    .unwrap_or(0),
            };
            let mut zona = [0u8; 16];
            if tipo
                .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut zona, None)
                .is_ok()
            {
                // MFVideoArea: dos desplazamientos (fracción y entero de 16 bits) y dos medidas.
                let entero = |i: usize| u32::from(u16::from_le_bytes([zona[i], zona[i + 1]]));
                let medida =
                    |i: usize| u32::from_le_bytes([zona[i], zona[i + 1], zona[i + 2], zona[i + 3]]);
                let (x, y, w, h) = (entero(2), entero(6), medida(8), medida(12));
                // Datos del archivo: solo se usan si caben en la imagen completa.
                if w > 0
                    && h > 0
                    && x.checked_add(w).is_some_and(|v| v <= ancho)
                    && y.checked_add(h).is_some_and(|v| v <= alto)
                {
                    let f = &mut self.forma;
                    (f.x, f.y, f.ancho, f.alto) = (x as usize, y as usize, w, h);
                }
            }
        }
        Ok(())
    }

    fn siguiente(&mut self, lienzo: &mut Lienzo) -> Resultado<Respuesta> {
        let leida = self.adelantada.take().unwrap_or_else(|| self.leer())?;
        let Some((muestra, tiempo_ms)) = leida else {
            return Ok(Respuesta::Fin);
        };
        self.copiar(&muestra, lienzo)?;
        let (ancho, alto) = self.forma.medidas();
        Ok(Respuesta::Imagen {
            ancho,
            alto,
            tiempo_ms,
        })
    }

    fn leer(&mut self) -> Resultado<Leida> {
        let malo = fallo(Fallo::ArchivoNoValido);
        // Un archivo dañado podría no dar nunca una imagen: se limita la espera.
        let inicio = Instant::now();
        while inicio.elapsed() < Duration::from_secs(5) {
            let (mut avisos, mut tiempo, mut muestra) = (0u32, 0i64, None);
            // SAFETY: punteros de salida válidos durante la llamada.
            unsafe {
                self.lector.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut avisos),
                    Some(&mut tiempo),
                    Some(&mut muestra),
                )
            }
            .map_err(&malo)?;
            if avisos & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                self.medidas()?;
            }
            if let Some(muestra) = muestra {
                let ms = (tiempo.max(0) / 10_000) as u64;
                // Un salto cae en una imagen completa anterior: se avanza hasta la pedida.
                if self.buscar_ms.is_some_and(|b| ms + 20 < b) {
                    continue;
                }
                self.buscar_ms = None;
                return Ok(Some((muestra, ms)));
            }
            if avisos & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
        Err((Fallo::ArchivoNoValido, 0))
    }

    fn copiar(&mut self, muestra: &IMFSample, lienzo: &mut Lienzo) -> Resultado<()> {
        let malo = fallo(Fallo::ArchivoNoValido);
        let (ancho, alto) = self.forma.medidas();
        let destino = lienzo
            .imagen(ancho, alto)
            .ok_or((Fallo::ImagenDemasiadoGrande, 0))?;
        // SAFETY: entre Lock y Unlock el búfer tiene `largo` bytes legibles; el
        // fragmento deja de usarse antes de Unlock.
        let hecho = unsafe {
            let bufer = muestra.ConvertToContiguousBuffer().map_err(&malo)?;
            let (mut datos, mut largo) = (std::ptr::null_mut(), 0u32);
            bufer
                .Lock(&mut datos, None, Some(&mut largo))
                .map_err(&malo)?;
            let hecho = if datos.is_null() {
                None
            } else {
                let origen = std::slice::from_raw_parts(datos.cast_const(), largo as usize);
                if self.nv12 {
                    pintar(origen, &self.forma, destino, &mut self.aparte)
                } else {
                    pintar_bgra(
                        origen,
                        &self.forma,
                        self.del_reves,
                        destino,
                        &mut self.aparte,
                    )
                }
            };
            bufer.Unlock().map_err(&malo)?;
            hecho
        };
        hecho.ok_or((Fallo::ArchivoNoValido, 0))
    }
}
