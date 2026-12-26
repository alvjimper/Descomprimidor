//! Qué se puede ver en la carpeta segura. Lista de permitidos: lo demás se bloquea.
use crate::{Aviso, Motivo};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Bytes iniciales que hacen falta para `confirmar`.
pub const CABECERA: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tipo {
    Pdf,
    Jpg,
    Png,
    Gif,
    Webp,
    Bmp,
    Texto,
    /// MP4, M4A, M4V y MOV.
    Mp4,
    /// MKV y WebM.
    Matroska,
    Mp3,
    Wav,
    Flac,
    /// Se abre en la propia app, contando un nivel más.
    Comprimido,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bloqueo {
    Ruta(Motivo),
    Enganoso(Aviso),
    TipoNoPermitido(String),
    /// El antivirus de Windows no deja leerlo.
    Antivirus,
    /// La extensión dice una cosa y el contenido otra.
    ContenidoDistinto {
        dice: Tipo,
        es: &'static str,
    },
}

impl fmt::Display for Tipo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Pdf => "documento PDF",
            Self::Jpg => "imagen JPG",
            Self::Png => "imagen PNG",
            Self::Gif => "imagen GIF",
            Self::Webp => "imagen WebP",
            Self::Bmp => "imagen BMP",
            Self::Texto => "texto",
            Self::Mp4 => "vídeo o audio MP4",
            Self::Matroska => "vídeo MKV o WebM",
            Self::Mp3 => "audio MP3",
            Self::Wav => "audio WAV",
            Self::Flac => "audio FLAC",
            Self::Comprimido => "archivo comprimido",
        })
    }
}

impl fmt::Display for Bloqueo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ruta(m) => m.fmt(f),
            Self::Enganoso(a) => a.fmt(f),
            Self::Antivirus => f.write_str("tu antivirus lo ha detectado como peligroso"),
            Self::TipoNoPermitido(e) if e.is_empty() => {
                f.write_str("no tiene extensión, así que no se sabe qué es")
            }
            Self::TipoNoPermitido(e) => write!(f, "los archivos .{e} no están permitidos"),
            Self::ContenidoDistinto { dice, es } => {
                write!(f, "dice ser {dice}, pero su contenido es {es}")
            }
        }
    }
}

/// Primer control, solo con el nombre: lo que no pasa ni siquiera se extrae.
pub fn por_nombre(partes: &[String], avisos: &[Aviso]) -> Result<Tipo, Bloqueo> {
    if let Some(a) = avisos.iter().find(|a| **a != Aviso::Ejecutable) {
        return Err(Bloqueo::Enganoso(*a));
    }
    let nombre = partes.last().map_or("", String::as_str);
    let ext = nombre
        .rsplit_once('.')
        .map_or(String::new(), |(_, e)| e.to_lowercase());
    Ok(match ext.as_str() {
        "pdf" => Tipo::Pdf,
        "jpg" | "jpeg" => Tipo::Jpg,
        "png" => Tipo::Png,
        "gif" => Tipo::Gif,
        "webp" => Tipo::Webp,
        "bmp" => Tipo::Bmp,
        "txt" | "md" | "csv" | "json" | "log" => Tipo::Texto,
        "mp4" | "m4v" | "m4a" | "mov" => Tipo::Mp4,
        "mkv" | "webm" => Tipo::Matroska,
        "mp3" => Tipo::Mp3,
        "wav" => Tipo::Wav,
        "flac" => Tipo::Flac,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "txz" | "zst" => Tipo::Comprimido,
        _ => {
            // El mensaje no debe servir para colar un texto larguísimo.
            let corta = crate::visible(&ext).chars().take(20).collect();
            return Err(Bloqueo::TipoNoPermitido(corta));
        }
    })
}

/// Lo que dicen los primeros bytes. Solo compara firmas en posiciones fijas.
fn firma(c: &[u8]) -> Option<(Option<Tipo>, &'static str)> {
    let en = |i: usize, f: &[u8]| c.get(i..i + f.len()) == Some(f);
    let si = |t: Tipo, n| Some((Some(t), n));
    let no = |n| Some((None, n));
    if en(0, b"%PDF-") {
        si(Tipo::Pdf, "un PDF")
    } else if en(0, b"\xFF\xD8\xFF") {
        si(Tipo::Jpg, "una imagen JPG")
    } else if en(0, b"\x89PNG\r\n\x1A\n") {
        si(Tipo::Png, "una imagen PNG")
    } else if en(0, b"GIF87a") || en(0, b"GIF89a") {
        si(Tipo::Gif, "una imagen GIF")
    } else if en(0, b"RIFF") && en(8, b"WEBP") {
        si(Tipo::Webp, "una imagen WebP")
    } else if en(0, b"RIFF") && en(8, b"WAVE") {
        si(Tipo::Wav, "audio WAV")
    } else if en(0, b"BM") && en(6, &[0; 4]) {
        si(Tipo::Bmp, "una imagen BMP")
    } else if en(4, b"ftyp") {
        si(Tipo::Mp4, "un MP4")
    } else if en(0, b"\x1A\x45\xDF\xA3") {
        si(Tipo::Matroska, "un MKV o WebM")
    } else if en(0, b"fLaC") {
        si(Tipo::Flac, "audio FLAC")
    } else if en(0, b"ID3") || cuadro_mp3(c) {
        si(Tipo::Mp3, "audio MP3")
    } else if [
        &b"PK\x03\x04"[..],
        b"PK\x05\x06",
        b"7z\xBC\xAF\x27\x1C",
        b"Rar!\x1A\x07",
        b"\x1F\x8B\x08",
        b"\xFD7zXZ\0",
        b"\x28\xB5\x2F\xFD",
    ]
    .iter()
    .any(|f| en(0, f))
        || en(257, b"ustar")
    {
        si(Tipo::Comprimido, "un comprimido (o un documento de Office)")
    } else if en(0, b"MZ") {
        no("un programa de Windows")
    } else if en(0, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        no("un documento de Office antiguo o un instalador MSI")
    } else if en(0, b"L\0\0\0\x01\x14\x02\0") {
        no("un acceso directo de Windows")
    } else if en(0, b"\x7FELF") {
        no("un programa de Linux")
    } else {
        None
    }
}

/// Cabecera de un fragmento MP3 sin etiquetas: capa III con valores posibles.
fn cuadro_mp3(c: &[u8]) -> bool {
    matches!(c, [0xFF, b, d, ..]
        if b & 0xE0 == 0xE0 && b & 0x18 != 0x08 && b & 0x06 == 0x02
            && d & 0xF0 != 0xF0 && d & 0xF0 != 0 && d & 0x0C != 0x0C)
}

/// Texto: sin ceros ni caracteres de control propios de un binario.
fn parece_texto(c: &[u8]) -> bool {
    let malo = |b: &u8| *b < 32 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B);
    match c {
        [0xFF, 0xFE, resto @ ..] => resto
            .as_chunks::<2>()
            .0
            .iter()
            .all(|p| p[1] != 0 || !malo(&p[0])),
        [0xFE, 0xFF, resto @ ..] => resto
            .as_chunks::<2>()
            .0
            .iter()
            .all(|p| p[0] != 0 || !malo(&p[1])),
        _ => !c.iter().any(malo),
    }
}

/// Segundo control, con el contenido ya extraído. `cabecera` son sus primeros bytes.
pub fn confirmar(tipo: Tipo, cabecera: &[u8]) -> Result<(), Bloqueo> {
    let distinto = |es| Err(Bloqueo::ContenidoDistinto { dice: tipo, es });
    match firma(cabecera) {
        Some((Some(t), _)) if t == tipo => Ok(()),
        // «MZ», «BM» o «ID3» también pueden ser el principio de un texto.
        Some((_, es)) if tipo == Tipo::Texto => {
            if parece_texto(cabecera) && !cabecera.starts_with(b"%PDF-") {
                Ok(())
            } else {
                distinto(es)
            }
        }
        Some((_, es)) => distinto(es),
        None if tipo == Tipo::Texto && parece_texto(cabecera) => Ok(()),
        None if cabecera.is_empty() => distinto("nada: está vacío"),
        None if parece_texto(cabecera) => distinto("texto"),
        None => distinto("de un tipo desconocido"),
    }
}

/// El tipo según el contenido, sin saber el nombre. `None` si no es nada permitido.
pub fn por_contenido(cabecera: &[u8]) -> Option<Tipo> {
    firma(cabecera)
        .and_then(|(t, _)| t)
        .into_iter()
        .chain([Tipo::Texto])
        .find(|t| confirmar(*t, cabecera).is_ok())
}

/// Texto para enseñar: conserva saltos y tabuladores; lo que podría alterar cómo se
/// lee el resto se muestra como código.
pub fn texto_visible(texto: &str) -> String {
    let mut s = String::with_capacity(texto.len());
    for (i, linea) in texto.split('\n').enumerate() {
        if i > 0 {
            s.push('\n');
        }
        let linea = linea.strip_suffix('\r').unwrap_or(linea);
        for (j, trozo) in linea.split('\t').enumerate() {
            if j > 0 {
                s.push('\t');
            }
            s.push_str(&crate::visible(trozo));
        }
    }
    s
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn tipo(n: &str) -> Result<Tipo, Bloqueo> {
        let p = vec![n.to_owned()];
        por_nombre(&p, &crate::avisos(&p))
    }

    #[test]
    fn solo_pasa_lo_permitido() {
        for n in [
            "a.exe",
            "a.dll",
            "a.msi",
            "a.bat",
            "a.cmd",
            "a.ps1",
            "a.vbs",
            "a.js",
            "a.lnk",
            "a.scr",
            "a.hta",
            "a.reg",
            "a.docx",
            "a.xlsm",
            "a.html",
            "a.svg",
            "a.xyz",
            "a",
            "a.pdf.exe",
            "a\u{202E}fdp.exe",
            "a\u{200B}.pdf",
            "a.",
            ".pdf ",
        ] {
            assert!(tipo(n).is_err(), "{n}");
        }
        assert_eq!(tipo("Informe.PDF"), Ok(Tipo::Pdf));
        assert_eq!(tipo("x.tar.gz"), Ok(Tipo::Comprimido));
    }

    #[test]
    fn el_contenido_manda() {
        assert!(confirmar(Tipo::Pdf, b"%PDF-1.7 ...").is_ok());
        assert!(confirmar(Tipo::Texto, "año\t1\r\n".as_bytes()).is_ok());
        assert!(confirmar(Tipo::Texto, b"MZ es una sigla").is_ok());
        assert!(confirmar(Tipo::Texto, b"\xFF\xFEh\0o\0").is_ok());
        assert!(confirmar(Tipo::Texto, b"").is_ok());
        assert!(confirmar(Tipo::Mp3, b"\xFF\xFB\x90\x00").is_ok());
        for (t, c) in [
            (Tipo::Pdf, &b"MZ\x90\0"[..]),
            (Tipo::Pdf, b"MZ%PDF-1.7"),
            (Tipo::Pdf, b""),
            (Tipo::Png, b"\xFF\xD8\xFF\xE0"),
            (Tipo::Texto, b"MZ\x90\0\x03"),
            (Tipo::Texto, b"hola\0"),
            (Tipo::Jpg, b"<svg>"),
        ] {
            assert!(confirmar(t, c).is_err(), "{t:?} {c:?}");
        }
    }

    #[test]
    fn el_texto_conserva_saltos_y_ensena_lo_oculto() {
        assert_eq!(
            texto_visible("a\r\n\tb\u{202E}c\0"),
            "a\n\tb[U+202E]c[U+0000]"
        );
    }
}
