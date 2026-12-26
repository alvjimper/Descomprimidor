//! Conversación con un visor enjaulado. Cada archivo tiene el suyo, y todo lo que
//! responde se comprueba antes de usarlo.
use crate::sonido::{Mando, Sonido};
use aislamiento::{Config, ErrorJaula, Jaula, MemoriaCompartida, lanzar};
use politica::{Tipo, texto_visible};
use protocolo::extractor::Secreto;
use protocolo::*;
use std::fmt;
use std::fs::File;
use std::io;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;

/// Suficiente para una imagen de 4096 × 4096.
const CAPACIDAD: u32 = 64 << 20;
const CAPACIDAD_SONIDO: u32 = 8 << 20;
const ESPERA: Duration = Duration::from_secs(10);
const DIA_MS: u64 = 24 * 3600 * 1000;

#[derive(Debug)]
pub enum ErrorVista {
    Aislamiento(ErrorJaula),
    /// El visor se cerró, calló o respondió algo sin sentido. La app sigue.
    Caido(&'static str),
    Fallo(Fallo),
    SinVisor,
}
impl fmt::Display for ErrorVista {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aislamiento(e) => {
                write!(f, "no se pudo aislar el visor, así que no se abre: {e}")
            }
            Self::Caido(q) => write!(
                f,
                "el visor aislado {q}; el resto de la app no se ve afectado"
            ),
            Self::SinVisor => f.write_str("este tipo de archivo no se ve en el visor"),
            Self::Fallo(q) => f.write_str(match q {
                Fallo::OrdenInvalida => "error interno del visor",
                Fallo::MotorNoDisponible => {
                    "no se pudo preparar el visor para este tipo de archivo"
                }
                Fallo::ArchivoNoValido => "el archivo está dañado o no es válido",
                Fallo::FaltaCodec => "está guardado con un códec que este visor no conoce",
                Fallo::ImagenDemasiadoGrande => "la imagen es demasiado grande",
                Fallo::ConClave => "el PDF está protegido con contraseña",
                Fallo::ClaveIncorrecta => "la contraseña no es correcta",
                Fallo::SinSalidaDeAudio => "este equipo no tiene una salida de sonido disponible",
                Fallo::SinVistaPrevia => {
                    "esta foto RAW no lleva dentro una vista previa que enseñar"
                }
            }),
        }
    }
}
impl std::error::Error for ErrorVista {}
pub(crate) type Resultado<T> = Result<T, ErrorVista>;

const RARA: ErrorVista = ErrorVista::Caido("dio una respuesta no válida y se ha cerrado");

pub struct Imagen {
    pub ancho: u32,
    pub alto: u32,
    pub tiempo_ms: u64,
    pub rgba: Vec<u8>,
}

/// Parte de un archivo de texto, lista para enseñar.
#[derive(Debug, PartialEq, Eq)]
pub struct Trozo {
    pub texto: String,
    /// Posición con la que pedir el siguiente. `None` si era el último.
    pub siguiente: Option<u64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EstadoMedios {
    pub posicion_ms: u64,
    pub reproduciendo: bool,
    pub fin: bool,
}

/// Un proceso aislado con un archivo abierto.
pub(crate) struct Visor {
    jaula: Jaula,
    entrada: File,
    respuestas: Receiver<io::Result<Respuesta>>,
    pub memoria: MemoriaCompartida,
}

pub struct Vista {
    visor: Visor,
    /// El sonido se descomprime en otro proceso aislado.
    sonido: Option<Sonido>,
    pub tipo: Tipo,
    pub paginas: u32,
    /// Presente en vídeo, audio e imágenes animadas.
    pub medios: Option<Medios>,
}

impl Vista {
    /// `archivo` se presta solo para leer.
    pub fn abrir(archivo: &File, tipo: Tipo, clave: Option<Secreto>) -> Resultado<Self> {
        let motor = match tipo {
            Tipo::Pdf => Motor::Pdf,
            Tipo::Mp4
            | Tipo::Matroska
            | Tipo::Mp3
            | Tipo::Wav
            | Tipo::Flac
            | Tipo::Avi
            | Tipo::Asf
            | Tipo::Mpeg
            | Tipo::Ts
            | Tipo::Ogg
            | Tipo::Aac => Motor::Video,
            Tipo::Heif => Motor::Foto,
            Tipo::Raw => Motor::Raw,
            Tipo::Jpg
            | Tipo::Png
            | Tipo::Gif
            | Tipo::Webp
            | Tipo::Bmp
            | Tipo::Tiff
            | Tipo::Ico
            | Tipo::Pnm
            | Tipo::Jxl
            | Tipo::Dds => Motor::Imagen,
            Tipo::Texto => Motor::Texto,
            Tipo::Comprimido => return Err(ErrorVista::SinVisor),
        };
        let (visor, (paginas, mut medios)) = Visor::abrir(archivo, motor, clave)?;
        let mut sonido = None;
        if let Some(m) = &mut medios
            && m.audio == Audio::Si
            && motor == Motor::Video
        {
            match Sonido::abrir(archivo) {
                Ok(s) => sonido = Some(s),
                Err(e) if !m.video => return Err(e),
                // Un vídeo se puede ver sin oírlo.
                Err(ErrorVista::Fallo(Fallo::SinSalidaDeAudio)) => m.audio = Audio::SinSalida,
                Err(ErrorVista::Fallo(_)) => m.audio = Audio::FaltaCodec,
                Err(e) => return Err(e),
            }
        }
        Ok(Self {
            visor,
            sonido,
            tipo,
            paginas,
            medios,
        })
    }

    fn rara(&self) -> ErrorVista {
        self.visor.rara()
    }
    fn pedir(&mut self, orden: &Orden) -> Resultado<Respuesta> {
        self.visor.pedir(orden)
    }

    fn imagen(&mut self, orden: &Orden) -> Resultado<Option<Imagen>> {
        match self.pedir(orden)? {
            Respuesta::Imagen {
                ancho,
                alto,
                tiempo_ms,
            } => {
                let bytes = bytes_imagen(ancho, alto, self.visor.memoria.capacidad());
                let Some(mut rgba) = bytes.and_then(|b| self.visor.memoria.copiar(b)) else {
                    return Err(self.rara());
                };
                for p in rgba.as_chunks_mut::<4>().0 {
                    p.swap(0, 2);
                    p[3] = 255;
                }
                Ok(Some(Imagen {
                    ancho,
                    alto,
                    tiempo_ms,
                    rgba,
                }))
            }
            Respuesta::Fin => Ok(None),
            _ => Err(self.rara()),
        }
    }

    /// Dibuja una página o imagen, sin deformarla, para que quepa en esas medidas.
    /// Para acercar el zoom se piden medidas mayores.
    pub fn pagina(&mut self, indice: u32, ancho: u32, alto: u32) -> Resultado<Imagen> {
        let orden = Orden::Pagina {
            indice,
            ancho: ancho.clamp(1, 4096),
            alto: alto.clamp(1, 4096),
        };
        match self.imagen(&orden)? {
            Some(i) => Ok(i),
            None => Err(self.rara()),
        }
    }

    /// Siguiente fotograma. `None` al terminar; si se pide otro, una animación vuelve a empezar.
    pub fn fotograma(&mut self) -> Resultado<Option<Imagen>> {
        self.imagen(&Orden::Fotograma)
    }

    /// Busca en una página del PDF. Devuelve dónde aparece.
    pub fn buscar(&mut self, indice: u32, texto: &str) -> Resultado<Vec<Zona>> {
        if texto.is_empty() || texto.len() > BUSQUEDA_MAX {
            return Ok(Vec::new());
        }
        match self.pedir(&Orden::Buscar {
            indice,
            texto: texto.into(),
        })? {
            Respuesta::Zonas(z)
                if z.len() <= ZONAS_MAX
                    && z.iter()
                        .all(|z| z[0] <= z[2] && z[1] <= z[3] && z[2].max(z[3]) <= ZONA_MAX) =>
            {
                Ok(z)
            }
            _ => Err(self.rara()),
        }
    }

    pub fn leer(&mut self, desde: u64) -> Resultado<Trozo> {
        let Respuesta::Texto {
            bytes,
            siguiente,
            fin,
        } = self.pedir(&Orden::Leer { desde })?
        else {
            return Err(self.rara());
        };
        let datos = self.visor.memoria.copiar(bytes as usize);
        match datos.map(String::from_utf8) {
            Some(Ok(t)) if fin || siguiente > desde => Ok(Trozo {
                texto: texto_visible(&t),
                siguiente: (!fin).then_some(siguiente),
            }),
            _ => Err(self.rara()),
        }
    }

    /// Sin sonido, el ritmo lo marca quien llama.
    fn sonar(&mut self, m: Mando) -> Resultado<EstadoMedios> {
        match &mut self.sonido {
            Some(s) => s.mandar(m),
            None => Ok(EstadoMedios::default()),
        }
    }
    pub fn reproducir(&mut self) -> Resultado<EstadoMedios> {
        self.sonar(Mando::Reproducir)
    }
    pub fn pausar(&mut self) -> Resultado<EstadoMedios> {
        self.sonar(Mando::Pausar)
    }
    pub fn ir(&mut self, ms: u64) -> Resultado<EstadoMedios> {
        if self.medios.is_some_and(|m| m.video)
            && !matches!(self.pedir(&Orden::Ir { ms })?, Respuesta::Hecho)
        {
            return Err(self.rara());
        }
        self.sonar(Mando::Ir(ms))
    }
    pub fn volumen(&mut self, por_cien: u8) -> Resultado<EstadoMedios> {
        self.sonar(Mando::Volumen(f32::from(por_cien.min(100)) / 100.0))
    }
    /// Posición del sonido, para que las imágenes vayan a su ritmo.
    pub fn estado(&mut self) -> Resultado<EstadoMedios> {
        match &self.sonido {
            Some(s) => s.estado(),
            None => Ok(EstadoMedios::default()),
        }
    }

    /// Solo para pruebas: cierra el visor de golpe.
    pub fn matar(&self) {
        self.visor.jaula.terminar();
    }
}

impl Visor {
    /// `archivo` se presta solo para leer. Devuelve también lo que dice que contiene.
    pub fn abrir(
        archivo: &File,
        motor: Motor,
        clave: Option<Secreto>,
    ) -> Resultado<(Self, (u32, Option<Medios>))> {
        let exe = match motor {
            Motor::Video | Motor::Sonido | Motor::Foto => "visor.exe",
            Motor::Pdf | Motor::Imagen | Motor::Raw | Motor::Texto => "visor-simple.exe",
        };
        let programa = std::env::current_exe()
            .map_err(|_| ErrorVista::SinVisor)?
            .with_file_name(exe);
        let mut cfg = Config::nueva(&programa, &[]);
        // Un vídeo 8K guarda muchas imágenes a la vez para descomprimir las siguientes.
        if matches!(motor, Motor::Video | Motor::Foto) {
            cfg.memoria_max = 2 << 30;
        }
        let capacidad = if motor == Motor::Sonido {
            CAPACIDAD_SONIDO
        } else {
            CAPACIDAD
        };
        let preparar = |e: windows::core::Error| {
            ErrorVista::Aislamiento(ErrorJaula::Preparar("memoria compartida", e))
        };
        let memoria = MemoriaCompartida::crear(capacidad).map_err(preparar)?;
        let mut jaula = lanzar(&cfg).map_err(ErrorVista::Aislamiento)?;
        let (Some(entrada), Some(mut salida)) = (jaula.entrada.take(), jaula.salida.take()) else {
            return Err(RARA);
        };
        // Un visor atacado podría callarse: se lee en otro hilo y se espera con límite.
        let (tx, respuestas) = sync_channel(1);
        std::thread::spawn(move || {
            loop {
                let r = recibir::<Respuesta>(&mut salida);
                let fin = r.is_err();
                if tx.send(r).is_err() || fin {
                    break;
                }
            }
        });
        let orden = Orden::Abrir {
            motor,
            archivo: jaula
                .prestar_lectura(archivo)
                .map_err(ErrorVista::Aislamiento)?,
            memoria: jaula
                .prestar_memoria(&memoria)
                .map_err(ErrorVista::Aislamiento)?,
            capacidad,
            clave,
        };
        let mut v = Self {
            jaula,
            entrada,
            respuestas,
            memoria,
        };
        match v.pedir(&orden)? {
            Respuesta::Listo { paginas, medios }
                if paginas > 0 && medios.is_none_or(|m| m.duracion_ms <= DIA_MS * 365) =>
            {
                Ok((v, (paginas, medios)))
            }
            _ => Err(v.rara()),
        }
    }

    pub fn rara(&self) -> ErrorVista {
        self.jaula.terminar();
        RARA
    }

    pub fn pedir(&mut self, orden: &Orden) -> Resultado<Respuesta> {
        // Una respuesta que nadie pidió delata a un visor manipulado.
        if let Ok(Ok(_)) = self.respuestas.try_recv() {
            return Err(self.rara());
        }
        if enviar(&mut self.entrada, orden).is_err() {
            return Err(ErrorVista::Caido("se cerró"));
        }
        match self.respuestas.recv_timeout(ESPERA) {
            Ok(Ok(Respuesta::Error { fallo, .. })) => Err(ErrorVista::Fallo(fallo)),
            Ok(Ok(r)) => Ok(r),
            Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidData => Err(self.rara()),
            Ok(Err(_)) => Err(ErrorVista::Caido("se cerró")),
            Err(_) => {
                self.jaula.terminar();
                Err(ErrorVista::Caido("no respondía y se ha cerrado"))
            }
        }
    }
}
