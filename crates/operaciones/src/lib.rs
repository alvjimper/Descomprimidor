//! Lado principal: abre comprimidos y extrae sin interpretar su contenido.
//! El trabajo peligroso lo hace un proceso enjaulado; aquí se decide dónde va
//! cada cosa, se vigila lo que ocurre y se comprueba el resultado.

mod boveda;
mod comprimido;
mod destino;
mod extraer;
mod fragmentos;
mod marca;
mod paralelo;
mod proceso;
pub mod sistema;
mod sonido;
mod vista;

pub use boveda::{AVISO_EXPORTAR, Boveda, Guardado, InformeSeguro};
pub use comprimido::{Apertura, Comprimido, Elemento};
pub use extraer::{Conflicto, Informe, Opciones, Progreso};
pub use fragmentos::mismo_comprimido;
pub use marca::Marca;
pub use protocolo::extractor::{FalloExtractor, Formato, Secreto};
pub use protocolo::{Audio, Medios, Zona};
pub use vista::{ErrorVista, EstadoMedios, Imagen, Trozo, Vista};

use aislamiento::ErrorJaula;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum ErrorOp {
    Io(&'static str, io::Error),
    Aislamiento(ErrorJaula),
    /// En la red, o no se puede asegurar que no: la app nunca se conecta a otro equipo.
    EnLaRed,
    /// En la nube: abrirlo haría que Windows lo descargase.
    SinDescargar,
    FormatoDesconocido,
    DemasiadoAnidado,
    /// Nombre del que falta, entre otros que sí están.
    FaltaFragmento(String),
    /// Dos archivos dicen ser el mismo fragmento.
    FragmentoRepetido(PathBuf),
    /// Están todos los que se ven, pero no forman un comprimido entero.
    FragmentosIncompletos,
    /// El extractor se cerró, calló o envió algo sin sentido.
    ExtractorCaido(&'static str),
    Rechazado(FalloExtractor),
    NecesitaClave,
    ClaveIncorrecta,
    /// Otra ventana de la app está usando la carpeta segura.
    BovedaEnUso,
    /// La escribió una versión posterior: no se toca nada.
    BovedaNueva,
    NoEsta,
    Bloqueado(politica::Bloqueo),
    Visor(ErrorVista),
    /// Hay que enseñar `AVISO_EXPORTAR` y que el usuario acepte.
    ConfirmarExportacion,
    /// Elementos (por posición) que el usuario debe aceptar expresamente.
    NecesitaConfirmacion(Vec<usize>),
    YaExisten(Vec<PathBuf>),
    DestinoOcupado(PathBuf),
    EnlaceEnDestino(PathBuf),
    SinEspacio,
    Limite,
    /// Lo escrito no coincide con lo anunciado, o no es un archivo normal.
    ResultadoSospechoso,
    Cancelado,
}

impl fmt::Display for ErrorOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(que, e) => write!(f, "{que}: {e}"),
            Self::Aislamiento(e) => {
                write!(f, "no se pudo aislar el proceso, así que no se abre: {e}")
            }
            Self::EnLaRed => f.write_str(
                "está fuera de este equipo, y la app nunca se conecta a la red; usa una carpeta de este equipo",
            ),
            Self::SinDescargar => f.write_str(
                "está en la nube sin descargar, y la app nunca se conecta a la red; descárgalo antes a este equipo",
            ),
            Self::FormatoDesconocido => f.write_str("no es un comprimido de un formato admitido"),
            Self::FaltaFragmento(n) => write!(
                f,
                "está dividido en fragmentos y falta {}; ponlos todos en la misma carpeta",
                politica::visible(n)
            ),
            Self::FragmentoRepetido(p) => {
                write!(f, "hay dos fragmentos con el mismo número: {}", ruta_visible(p))
            }
            Self::FragmentosIncompletos => f.write_str(
                "está dividido en fragmentos y no encajan: puede faltar el último, o alguno está dañado",
            ),
            Self::DemasiadoAnidado => f.write_str("hay demasiados comprimidos dentro de otros"),
            Self::ExtractorCaido(que) => write!(f, "el extractor aislado falló ({que})"),
            Self::Rechazado(r) => f.write_str(match r {
                FalloExtractor::Danado => "el comprimido está dañado",
                FalloExtractor::MetodoNoAdmitido => "usa un método de compresión no admitido",
                FalloExtractor::Cifrado => "está protegido con contraseña",
                FalloExtractor::ClaveIncorrecta => "la contraseña no es correcta",
                FalloExtractor::DemasiadaMemoria => "necesita más memoria de la permitida",
                FalloExtractor::VariosVolumenes => {
                    "está dividido en varias partes y falta alguna"
                }
                FalloExtractor::DemasiadosElementos => "contiene demasiados elementos",
                FalloExtractor::DemasiadosBytes => {
                    "ocupa mucho más de lo permitido: puede ser una bomba de compresión"
                }
                FalloExtractor::Escritura => "no se pudo escribir en el disco",
                FalloExtractor::Protocolo => "error interno del extractor",
            }),
            Self::NecesitaClave => f.write_str("está protegido con contraseña"),
            Self::ClaveIncorrecta => {
                f.write_str("la contraseña no es correcta, o el contenido está dañado")
            }
            Self::NecesitaConfirmacion(v) => {
                write!(f, "{} elementos necesitan tu confirmación", v.len())
            }
            Self::YaExisten(v) => write!(f, "{} archivos ya existen en el destino", v.len()),
            Self::DestinoOcupado(p) => {
                write!(f, "algo en el destino impide crear {}", ruta_visible(p))
            }
            Self::EnlaceEnDestino(p) => {
                write!(f, "{} es un enlace que lleva a otro sitio", ruta_visible(p))
            }
            Self::SinEspacio => f.write_str("no hay espacio libre suficiente"),
            Self::Limite => {
                f.write_str("ocupa mucho más de lo permitido: puede ser una bomba de compresión")
            }
            Self::ResultadoSospechoso => {
                f.write_str("el resultado no es el esperado y se ha descartado")
            }
            Self::Cancelado => f.write_str("cancelado"),
            Self::BovedaEnUso => f.write_str("la carpeta segura ya está abierta en otra ventana"),
            Self::BovedaNueva => {
                f.write_str("la creó una versión más nueva de la app; actualízala para usarla")
            }
            Self::NoEsta => f.write_str("ya no está en la carpeta segura"),
            Self::Visor(e) => e.fmt(f),
            Self::Bloqueado(b) => write!(f, "bloqueado: {b}"),
            Self::ConfirmarExportacion => f.write_str(AVISO_EXPORTAR),
        }
    }
}
impl std::error::Error for ErrorOp {}

/// Una ruta para enseñar: parte de ella puede venir del comprimido.
pub fn ruta_visible(p: &Path) -> String {
    politica::visible(&p.to_string_lossy())
}

pub type Resultado<T> = Result<T, ErrorOp>;

trait Contexto<T> {
    fn en(self, que: &'static str) -> Resultado<T>;
}
impl<T> Contexto<T> for io::Result<T> {
    fn en(self, que: &'static str) -> Resultado<T> {
        self.map_err(|e| ErrorOp::Io(que, e))
    }
}
