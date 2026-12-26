//! Mensajes del proceso extractor.
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroizing;

/// Contraseña. Nunca aparece en textos ni registros y se borra de la memoria al
/// dejar de usarse.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secreto(Zeroizing<String>);

impl Secreto {
    pub const LARGO_MAX: usize = 1024;

    /// `None` si está vacía o es demasiado larga.
    pub fn nuevo(texto: Zeroizing<String>) -> Option<Self> {
        (1..=Self::LARGO_MAX)
            .contains(&texto.len())
            .then_some(Self(texto))
    }
    /// Solo para entregarla a la librería que descifra.
    pub fn revelar(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Secreto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[oculta]")
    }
}

/// Los nombres pueden ser largos; por encima de esto se recortan.
pub const NOMBRE_MAX: usize = 8 << 10;
pub const MENSAJE_EXTRACTOR_MAX: usize = 64 << 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Formato {
    Zip,
    Tar,
    SieteZ,
    Rar,
    Gz,
    Xz,
    Zst,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Peticion {
    /// Con `listar`, responde con todos los elementos y termina.
    Abrir {
        /// En orden, si está dividido en fragmentos.
        archivos: Vec<u64>,
        formato: Formato,
        listar: bool,
        elementos_max: u32,
        /// Bytes que se pueden escribir.
        total_max: u64,
        /// Bytes que se pueden descomprimir, aunque no se escriban.
        lectura_max: u64,
        clave: Option<Secreto>,
        /// Al listar un TAR comprimido: archivo vacío, prestado solo para escribir, donde
        /// dejarlo ya descomprimido, y cuánto cabe.
        copia: Option<(u64, u64)>,
    },
    /// `destino` es un archivo vacío ya creado, prestado solo para escribir.
    /// Los índices se piden siempre en orden creciente.
    Extraer {
        indice: u32,
        destino: u64,
    },
    Fin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Clase {
    Archivo,
    Carpeta,
    Enlace,
    Especial,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entrada {
    /// Vacío si el formato no guarda nombre (GZ, XZ y ZST).
    pub nombre: String,
    /// Tamaños declarados por el comprimido: orientativos, pueden mentir.
    pub bytes: Option<u64>,
    pub clase: Clase,
    pub cifrado: bool,
    /// Segundos desde 1970. En ZIP es la hora local, sin zona.
    pub modificado: Option<i64>,
    pub hora_local: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FalloExtractor {
    Danado,
    MetodoNoAdmitido,
    /// Hace falta contraseña.
    Cifrado,
    /// Con algunos formatos no se distingue de un archivo dañado.
    ClaveIncorrecta,
    DemasiadaMemoria,
    VariosVolumenes,
    DemasiadosElementos,
    DemasiadosBytes,
    Escritura,
    Protocolo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Novedad {
    Entrada(Entrada),
    /// Con cero bytes solo indica que sigue trabajando.
    Avance {
        bytes: u64,
    },
    Hecho {
        indice: u32,
        bytes: u64,
    },
    /// Solo falla este elemento.
    Fallido {
        indice: u32,
        fallo: FalloExtractor,
    },
    /// La copia descomprimida está entera y su suma de control es correcta.
    Copiado {
        bytes: u64,
    },
    /// Falla toda la operación.
    Fatal(FalloExtractor),
    Fin,
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_clave_viaja_pero_no_se_muestra() {
        let clave = Secreto::nuevo(Zeroizing::new("sésamo".into()));
        assert!(clave.is_some());
        let p = Peticion::Abrir {
            archivos: vec![1, 2],
            formato: Formato::Rar,
            listar: true,
            elementos_max: 1,
            total_max: 1,
            lectura_max: 1,
            clave,
            copia: None,
        };
        assert!(!format!("{p:?}").contains("sésamo"));
        let mut datos = Vec::new();
        crate::enviar(&mut datos, &p).unwrap();
        assert_eq!(crate::recibir::<Peticion>(&mut &datos[..]).unwrap(), p);
        assert!(Secreto::nuevo(Zeroizing::new(String::new())).is_none());
    }
}
