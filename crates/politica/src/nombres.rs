//! Convierte el nombre que trae un comprimido en una ruta relativa segura.
//! Adaptado de ZiFile (MIT, © 2026 ZiCode); véase `terceros/zifile`.
use std::fmt;

const PROFUNDIDAD_MAX: usize = 64;
const LARGO_MAX: usize = 1024;
const PARTE_MAX: usize = 255;

/// Por qué no se extrae un elemento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Motivo {
    NombreVacio,
    SaleDelDestino,
    RutaAbsoluta,
    FlujoAlternativo,
    NombreReservado,
    CaracterNoValido,
    RutaDemasiadoLarga,
    Enlace,
    TipoEspecial,
    Repetido,
}

impl fmt::Display for Motivo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NombreVacio => "no tiene nombre",
            Self::SaleDelDestino => "intenta salir de la carpeta de destino (..)",
            Self::RutaAbsoluta => "intenta escribir en una ruta fija del equipo",
            Self::FlujoAlternativo => "intenta esconder datos en otro archivo (:)",
            Self::NombreReservado => "usa un nombre reservado por Windows",
            Self::CaracterNoValido => "su nombre tiene caracteres o finales no válidos en Windows",
            Self::RutaDemasiadoLarga => "su ruta es demasiado larga o profunda",
            Self::Enlace => "es un enlace a otra ubicación",
            Self::TipoEspecial => "no es un archivo ni una carpeta normal",
            Self::Repetido => "otro elemento ya usa ese mismo nombre",
        })
    }
}

/// Partes de la ruta ya comprobadas. Se rechaza lo dudoso en vez de corregirlo:
/// un nombre corregido podría acabar donde nadie espera.
pub fn ruta_segura(nombre: &str) -> Result<Vec<String>, Motivo> {
    if nombre.encode_utf16().count() > LARGO_MAX {
        return Err(Motivo::RutaDemasiadoLarga);
    }
    let nombre = nombre.replace('\\', "/");
    let bytes = nombre.as_bytes();
    if nombre.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return Err(Motivo::RutaAbsoluta);
    }
    let mut partes = Vec::new();
    for parte in nombre.split('/') {
        match parte {
            "" | "." => {}
            ".." => return Err(Motivo::SaleDelDestino),
            _ => {
                validar_parte(parte)?;
                partes.push(parte.to_owned());
            }
        }
    }
    match partes.len() {
        0 => Err(Motivo::NombreVacio),
        n if n > PROFUNDIDAD_MAX => Err(Motivo::RutaDemasiadoLarga),
        _ => Ok(partes),
    }
}

fn validar_parte(parte: &str) -> Result<(), Motivo> {
    if parte.contains(':') {
        return Err(Motivo::FlujoAlternativo);
    }
    if parte.ends_with(['.', ' '])
        || parte
            .chars()
            .any(|c| c < ' ' || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(Motivo::CaracterNoValido);
    }
    if parte.encode_utf16().count() > PARTE_MAX {
        return Err(Motivo::RutaDemasiadoLarga);
    }
    // Windows ignora la extensión y los espacios: «CON .txt» también es CON.
    let base = parte.split('.').next().unwrap_or(parte).trim_end();
    let base = base.to_ascii_uppercase();
    let puerto = |p: &str| {
        base.strip_prefix(p).is_some_and(|n| {
            let mut c = n.chars();
            matches!(c.next(), Some('0'..='9' | '¹' | '²' | '³')) && c.next().is_none()
        })
    };
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || puerto("COM")
        || puerto("LPT")
    {
        return Err(Motivo::NombreReservado);
    }
    Ok(())
}

/// Windows no distingue mayúsculas: «A.txt» y «a.TXT» son el mismo archivo.
pub fn clave(partes: &[String]) -> String {
    let mayuscula = |c: char| {
        // Como NTFS, letra a letra: «ß» no pasa a ser «SS».
        let mut m = c.to_uppercase();
        match (m.next(), m.next()) {
            (Some(u), None) => u,
            _ => c,
        }
    };
    partes.join("/").chars().map(mayuscula).collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn acepta_rutas_normales() {
        for (n, r) in [
            (
                "carpeta\\子目录/año.txt",
                vec!["carpeta", "子目录", "año.txt"],
            ),
            ("./a//b/", vec!["a", "b"]),
            (".gitignore", vec![".gitignore"]),
            ("COMEDIA.txt", vec!["COMEDIA.txt"]),
            ("com10.txt", vec!["com10.txt"]),
            ("...a", vec!["...a"]),
        ] {
            assert_eq!(ruta_segura(n).unwrap(), r, "{n}");
        }
    }

    #[test]
    fn rechaza_rutas_peligrosas() {
        use Motivo::*;
        let largo = "a".repeat(256);
        let profundo = "a/".repeat(65);
        for (n, m) in [
            ("", NombreVacio),
            ("./", NombreVacio),
            ("../x", SaleDelDestino),
            ("a/../../x", SaleDelDestino),
            ("a\\..\\x", SaleDelDestino),
            ("/etc/x", RutaAbsoluta),
            ("\\\\servidor\\x", RutaAbsoluta),
            ("\\\\?\\C:\\x", RutaAbsoluta),
            ("C:\\Windows\\x", RutaAbsoluta),
            ("c:x", RutaAbsoluta),
            ("a.txt:oculto", FlujoAlternativo),
            ("a/C:/x", FlujoAlternativo),
            ("nota::$DATA", FlujoAlternativo),
            ("CON", NombreReservado),
            ("a/aux.txt", NombreReservado),
            ("con .txt", NombreReservado),
            ("LPT9.log", NombreReservado),
            ("com¹", NombreReservado),
            ("conin$", NombreReservado),
            ("a.", CaracterNoValido),
            ("a /b", CaracterNoValido),
            (".. /x", CaracterNoValido),
            ("a\0b", CaracterNoValido),
            ("a?b", CaracterNoValido),
            ("a\nb", CaracterNoValido),
            (largo.as_str(), RutaDemasiadoLarga),
            (profundo.as_str(), RutaDemasiadoLarga),
        ] {
            assert_eq!(ruta_segura(n), Err(m), "{n:?}");
        }
    }

    #[test]
    fn la_clave_ignora_mayusculas() {
        let c = |n| clave(&ruta_segura(n).unwrap());
        assert_eq!(c("Ñu/A.txt"), c("ñU\\a.TXT"));
        assert_ne!(c("maße"), c("masse"));
    }
}
