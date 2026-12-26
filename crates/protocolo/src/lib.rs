//! Mensajes entre el proceso principal y los procesos aislados.
//!
//! Todo lo que llega de un proceso aislado se trata como dato no fiable:
//! longitud máxima, tipos cerrados y comprobación de medidas antes de usarlo.
#![forbid(unsafe_code)]

pub mod extractor;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

/// Ningún mensaje legítimo se acerca a este tamaño.
pub const MENSAJE_MAX: usize = 4096;
/// Lado máximo de una imagen, en píxeles.
pub const LADO_MAX: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Motor {
    Pdf,
    /// Las imágenes de un vídeo.
    Video,
    Imagen,
    Texto,
    /// HEIC y AVIF.
    Foto,
    /// El sonido de un vídeo o de un archivo de audio.
    Sonido,
    /// Foto de cámara sin revelar: se enseña la vista previa que lleva dentro.
    Raw,
}

/// El sonido sale de la jaula siempre igual: números de 32 bits, dos canales y este ritmo.
pub const CANALES: usize = 2;
pub const RITMO: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audio {
    No,
    Si,
    FaltaCodec,
    /// El equipo no tiene salida de sonido.
    SinSalida,
}

/// Lo que se reproduce: vídeo, audio o una imagen animada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Medios {
    /// Cero si no se sabe.
    pub duracion_ms: u64,
    pub video: bool,
    /// Hay vídeo, pero en un formato que el visor no conoce.
    pub falta_codec_video: bool,
    pub audio: Audio,
}

/// Rectángulo dentro de una página: izquierda, arriba, derecha y abajo, de 0 a `ZONA_MAX`.
pub type Zona = [u16; 4];
pub const ZONA_MAX: u16 = 10_000;
/// Resultados por página que caben en un mensaje.
pub const ZONAS_MAX: usize = 250;
pub const BUSQUEDA_MAX: usize = 400;

/// Del proceso principal al visor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orden {
    /// `archivo` y `memoria` son accesos ya abiertos, nunca rutas.
    Abrir {
        motor: Motor,
        archivo: u64,
        memoria: u64,
        capacidad: u32,
        /// De un PDF protegido.
        clave: Option<extractor::Secreto>,
    },
    Pagina {
        indice: u32,
        ancho: u32,
        alto: u32,
    },
    /// Siguiente imagen de un vídeo o una animación, sin esperar a su momento.
    Fotograma,
    Buscar {
        indice: u32,
        texto: String,
    },
    /// Trozo de texto a partir de una posición dada antes por el visor.
    Leer {
        desde: u64,
    },
    /// Siguiente trozo de sonido.
    Sonido,
    Ir {
        ms: u64,
    },
    Cerrar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fallo {
    OrdenInvalida,
    MotorNoDisponible,
    ArchivoNoValido,
    FaltaCodec,
    ImagenDemasiadoGrande,
    /// PDF protegido con contraseña.
    ConClave,
    ClaveIncorrecta,
    SinSalidaDeAudio,
    /// Foto de cámara sin vista previa dentro.
    SinVistaPrevia,
}

/// Del visor al proceso principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Respuesta {
    Listo {
        paginas: u32,
        medios: Option<Medios>,
    },
    /// Texto UTF-8 en la memoria compartida.
    Texto {
        bytes: u32,
        siguiente: u64,
        fin: bool,
    },
    Zonas(Vec<Zona>),
    /// Parejas de números en la memoria compartida, y el momento de la primera.
    Sonido {
        cuadros: u32,
        tiempo_ms: u64,
    },
    /// Salto hecho.
    Hecho,
    /// Los píxeles BGRA, sin relleno, están en la memoria compartida.
    Imagen {
        ancho: u32,
        alto: u32,
        tiempo_ms: u64,
    },
    Fin,
    Error {
        fallo: Fallo,
        codigo: i32,
    },
}

pub fn enviar<T: Serialize>(salida: &mut impl Write, mensaje: &T) -> io::Result<()> {
    escribir(salida, mensaje, MENSAJE_MAX)?;
    salida.flush()
}

/// Como `enviar`, con otro máximo y sin forzar el envío inmediato.
pub fn escribir<T: Serialize>(salida: &mut impl Write, mensaje: &T, max: usize) -> io::Result<()> {
    // Capacidad de sobra para que un mensaje con contraseña no se copie al crecer.
    // Se borra al terminar.
    let datos = postcard::to_extend(mensaje, Vec::with_capacity(2048)).map_err(io::Error::other)?;
    let datos = Zeroizing::new(datos);
    if datos.len() > max {
        return Err(io::Error::other("mensaje demasiado largo"));
    }
    salida.write_all(&(datos.len() as u32).to_le_bytes())?;
    salida.write_all(&datos)
}

pub fn recibir<T: DeserializeOwned>(entrada: &mut impl Read) -> io::Result<T> {
    recibir_hasta(entrada, MENSAJE_MAX)
}

pub fn recibir_hasta<T: DeserializeOwned>(entrada: &mut impl Read, max: usize) -> io::Result<T> {
    let mut largo = [0; 4];
    entrada.read_exact(&mut largo)?;
    let largo = u32::from_le_bytes(largo) as usize;
    if largo == 0 || largo > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "longitud no válida",
        ));
    }
    let mut datos = Zeroizing::new(vec![0; largo]);
    entrada.read_exact(&mut datos)?;
    let (mensaje, resto) = postcard::take_from_bytes(&datos)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "mensaje no válido"))?;
    if !resto.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "sobran datos en el mensaje",
        ));
    }
    Ok(mensaje)
}

/// Devuelve los bytes que ocupa una imagen BGRA, o `None` si sus medidas no son aceptables.
pub fn bytes_imagen(ancho: u32, alto: u32, capacidad: usize) -> Option<usize> {
    if ancho == 0 || alto == 0 || ancho > LADO_MAX || alto > LADO_MAX {
        return None;
    }
    let bytes = (ancho as usize)
        .checked_mul(alto as usize)?
        .checked_mul(4)?;
    (bytes <= capacidad).then_some(bytes)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ida_y_vuelta() {
        let mensaje = Respuesta::Imagen {
            ancho: 640,
            alto: 360,
            tiempo_ms: 40,
        };
        let mut tubo = Vec::new();
        enviar(&mut tubo, &mensaje).unwrap();
        assert_eq!(recibir::<Respuesta>(&mut tubo.as_slice()).unwrap(), mensaje);
    }

    #[test]
    fn rechaza_longitudes_absurdas() {
        for largo in [0u32, MENSAJE_MAX as u32 + 1, u32::MAX] {
            let mut datos = largo.to_le_bytes().to_vec();
            datos.extend([0; 16]);
            assert!(recibir::<Respuesta>(&mut datos.as_slice()).is_err());
        }
    }

    #[test]
    fn rechaza_basura_sobrante_y_cortes() {
        let mut tubo = Vec::new();
        enviar(&mut tubo, &Respuesta::Fin).unwrap();
        tubo[0] += 1;
        tubo.push(0);
        assert!(recibir::<Respuesta>(&mut tubo.as_slice()).is_err());
        assert!(recibir::<Respuesta>(&mut [9u8, 0, 0, 0, 1].as_slice()).is_err());
    }

    #[test]
    fn cualquier_mensaje_corto_se_procesa_sin_panico() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                let datos = [3, 0, 0, 0, a, b, a ^ b];
                let _ = recibir::<Respuesta>(&mut datos.as_slice());
                let _ = recibir::<extractor::Novedad>(&mut datos.as_slice());
                let _ = recibir::<Orden>(&mut datos.as_slice());
            }
        }
    }

    #[test]
    fn valida_medidas() {
        assert_eq!(bytes_imagen(2, 3, 24), Some(24));
        assert_eq!(bytes_imagen(2, 3, 23), None);
        assert_eq!(bytes_imagen(0, 3, 100), None);
        assert_eq!(bytes_imagen(u32::MAX, u32::MAX, usize::MAX), None);
    }
}
