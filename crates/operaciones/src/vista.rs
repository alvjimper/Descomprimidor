//! Conversación con un visor enjaulado. Cada archivo tiene el suyo, y todo lo que
//! responde se comprueba antes de usarlo.
use aislamiento::{
    Config, ErrorJaula, Jaula, MemoriaCompartida, PERMISOS_DE_MEDIOS, lanzar, mitigacion,
};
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
            Self::Aislamiento(e) => write!(f, "no se pudo aislar el visor, así que no se abre: {e}"),
            Self::Caido(q) => write!(f, "el visor aislado {q}; el resto de la app no se ve afectado"),
            Self::SinVisor => f.write_str("este tipo de archivo no se ve en el visor"),
            Self::Fallo(q) => f.write_str(match q {
                Fallo::OrdenInvalida => "error interno del visor",
                Fallo::MotorNoDisponible => "no se pudo preparar el visor para este tipo de archivo",
                Fallo::ArchivoNoValido => "el archivo está dañado o no es válido",
                Fallo::FaltaCodec => {
                    "tu Windows no tiene el códec necesario para reproducirlo; la app no lo descarga"
                }
                Fallo::ImagenDemasiadoGrande => "la imagen es demasiado grande",
                Fallo::ConClave => "el PDF está protegido con contraseña",
                Fallo::ClaveIncorrecta => "la contraseña no es correcta",
                Fallo::SinSalidaDeAudio => "este equipo no tiene una salida de sonido disponible",
            }),
        }
    }
}
impl std::error::Error for ErrorVista {}
type Resultado<T> = Result<T, ErrorVista>;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EstadoMedios {
    pub posicion_ms: u64,
    pub reproduciendo: bool,
    pub fin: bool,
}

pub struct Vista {
    jaula: Jaula,
    entrada: File,
    respuestas: Receiver<io::Result<Respuesta>>,
    memoria: MemoriaCompartida,
    pub tipo: Tipo,
    pub paginas: u32,
    /// Presente en vídeo, audio e imágenes animadas.
    pub medios: Option<Medios>,
}

impl Vista {
    /// `archivo` se presta solo para leer.
    pub fn abrir(archivo: &File, tipo: Tipo, clave: Option<Secreto>) -> Resultado<Self> {
        let (motor, exe) = match tipo {
            Tipo::Pdf => (Motor::Pdf, "visor-simple.exe"),
            Tipo::Mp4 | Tipo::Matroska | Tipo::Mp3 | Tipo::Wav | Tipo::Flac => {
                (Motor::Video, "visor.exe")
            }
            Tipo::Jpg | Tipo::Png | Tipo::Gif | Tipo::Webp | Tipo::Bmp => {
                (Motor::Imagen, "visor-simple.exe")
            }
            Tipo::Texto => (Motor::Texto, "visor-simple.exe"),
            Tipo::Comprimido => return Err(ErrorVista::SinVisor),
        };
        let programa = std::env::current_exe()
            .map_err(|_| ErrorVista::SinVisor)?
            .with_file_name(exe);
        let mut cfg = Config::nueva(&programa, &[]);
        // Un vídeo 8K guarda muchas imágenes a la vez para descomprimir las siguientes.
        if motor == Motor::Video {
            cfg.memoria_max = 2 << 30;
            cfg.permisos = PERMISOS_DE_MEDIOS;
        } else {
            cfg.extra = mitigacion::SIN_WIN32K;
        }
        let preparar = |e: windows::core::Error| {
            ErrorVista::Aislamiento(ErrorJaula::Preparar("memoria compartida", e))
        };
        let memoria = MemoriaCompartida::crear(CAPACIDAD).map_err(preparar)?;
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
            capacidad: CAPACIDAD,
            clave,
        };
        let mut v = Self {
            jaula,
            entrada,
            respuestas,
            memoria,
            tipo,
            paginas: 0,
            medios: None,
        };
        match v.pedir(&orden)? {
            Respuesta::Listo { paginas, medios }
                if paginas > 0 && medios.is_none_or(|m| m.duracion_ms <= DIA_MS * 365) =>
            {
                (v.paginas, v.medios) = (paginas, medios);
                Ok(v)
            }
            _ => Err(v.rara()),
        }
    }

    fn rara(&self) -> ErrorVista {
        self.jaula.terminar();
        RARA
    }

    fn pedir(&mut self, orden: &Orden) -> Resultado<Respuesta> {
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

    fn imagen(&mut self, orden: &Orden) -> Resultado<Option<Imagen>> {
        match self.pedir(orden)? {
            Respuesta::Imagen {
                ancho,
                alto,
                tiempo_ms,
            } => {
                let bytes = bytes_imagen(ancho, alto, self.memoria.capacidad());
                let Some(mut rgba) = bytes.and_then(|b| self.memoria.copiar(b)) else {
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
        let datos = self.memoria.copiar(bytes as usize);
        match datos.map(String::from_utf8) {
            Some(Ok(t)) if fin || siguiente > desde => Ok(Trozo {
                texto: texto_visible(&t),
                siguiente: (!fin).then_some(siguiente),
            }),
            _ => Err(self.rara()),
        }
    }

    fn medios(&mut self, orden: &Orden) -> Resultado<EstadoMedios> {
        match self.pedir(orden)? {
            Respuesta::Estado {
                posicion_ms,
                reproduciendo,
                fin,
            } if posicion_ms <= DIA_MS * 365 => Ok(EstadoMedios {
                posicion_ms,
                reproduciendo,
                fin,
            }),
            _ => Err(self.rara()),
        }
    }
    pub fn reproducir(&mut self) -> Resultado<EstadoMedios> {
        self.medios(&Orden::Reproducir)
    }
    pub fn pausar(&mut self) -> Resultado<EstadoMedios> {
        self.medios(&Orden::Pausar)
    }
    pub fn ir(&mut self, ms: u64) -> Resultado<EstadoMedios> {
        self.medios(&Orden::Ir { ms })
    }
    pub fn volumen(&mut self, por_cien: u8) -> Resultado<EstadoMedios> {
        self.medios(&Orden::Volumen {
            por_cien: por_cien.min(100),
        })
    }
    /// Posición del sonido, para que las imágenes vayan a su ritmo.
    pub fn estado(&mut self) -> Resultado<EstadoMedios> {
        self.medios(&Orden::Estado)
    }

    /// Solo para pruebas: cierra el visor de golpe.
    pub fn matar(&self) {
        self.jaula.terminar();
    }
}
