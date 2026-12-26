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
    /// MP4, M4A, M4V, MOV y 3GP.
    Mp4,
    /// MKV y WebM.
    Matroska,
    Mp3,
    Wav,
    Flac,
    /// Se abre en la propia app, contando un nivel más.
    Comprimido,
    // El índice de la carpeta segura guarda la posición: los nuevos van siempre al final.
    Avi,
    /// WMV, WMA y ASF.
    Asf,
    /// MPEG-1 y MPEG-2: MPG y VOB.
    Mpeg,
    /// Vídeo de cámaras y televisión: TS, MTS y M2TS.
    Ts,
    Ogg,
    Aac,
    Tiff,
    Ico,
    /// PBM, PGM y PPM.
    Pnm,
    Dds,
    /// HEIC y AVIF.
    Heif,
    /// JPEG XL.
    Jxl,
    /// Fotos sin revelar de cámaras.
    Raw,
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
            Self::Avi => "vídeo AVI",
            Self::Asf => "vídeo o audio de Windows Media",
            Self::Mpeg => "vídeo MPEG",
            Self::Ts => "vídeo TS",
            Self::Ogg => "audio OGG u OPUS",
            Self::Aac => "audio AAC",
            Self::Tiff => "imagen TIFF",
            Self::Ico => "icono",
            Self::Pnm => "imagen PNM",
            Self::Dds => "imagen DDS",
            Self::Heif => "imagen HEIC o AVIF",
            Self::Jxl => "imagen JPEG XL",
            Self::Raw => "foto RAW de cámara",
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
        "jpg" | "jpeg" | "jpe" | "jfif" => Tipo::Jpg,
        "png" => Tipo::Png,
        "gif" => Tipo::Gif,
        "webp" => Tipo::Webp,
        "bmp" | "dib" => Tipo::Bmp,
        "txt" | "md" | "csv" | "json" | "log" => Tipo::Texto,
        "mp4" | "m4v" | "m4a" | "m4b" | "mov" | "qt" | "3gp" | "3gpp" | "3g2" => Tipo::Mp4,
        "mkv" | "webm" | "mka" | "weba" => Tipo::Matroska,
        "mp3" => Tipo::Mp3,
        "wav" => Tipo::Wav,
        "flac" => Tipo::Flac,
        "avi" | "divx" => Tipo::Avi,
        "wmv" | "wma" | "asf" => Tipo::Asf,
        "mpg" | "mpeg" | "mpe" | "m1v" | "m2v" | "vob" => Tipo::Mpeg,
        "ts" | "mts" | "m2ts" | "m2t" => Tipo::Ts,
        "ogg" | "oga" | "opus" => Tipo::Ogg,
        "aac" => Tipo::Aac,
        "tif" | "tiff" => Tipo::Tiff,
        "ico" => Tipo::Ico,
        "pbm" | "pgm" | "ppm" | "pnm" => Tipo::Pnm,
        "dds" => Tipo::Dds,
        "heic" | "heif" | "hif" | "avif" => Tipo::Heif,
        "jxl" => Tipo::Jxl,
        "dng" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "sr2" | "orf" | "rw2" | "raf" | "pef"
        | "srw" => Tipo::Raw,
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
    } else if en(0, b"RIFF") && en(8, b"AVI ") {
        si(Tipo::Avi, "un vídeo AVI")
    } else if en(0, b"BM") && en(6, &[0; 4]) {
        si(Tipo::Bmp, "una imagen BMP")
    } else if en(4, b"ftypcrx ") {
        si(Tipo::Raw, "una foto RAW")
    } else if en(4, b"ftyp")
        && [b"heic", b"heix", b"heim", b"heis", b"mif1", b"avif"]
            .iter()
            .any(|m| en(8, *m))
    {
        si(Tipo::Heif, "una imagen HEIC o AVIF")
    } else if en(4, b"ftyp")
        // Los MOV antiguos empiezan directamente por uno de estos bloques.
        || (c.first() == Some(&0) && [b"moov", b"mdat", b"wide", b"free", b"skip"].iter().any(|m| en(4, *m)))
    {
        si(Tipo::Mp4, "un MP4")
    } else if en(0, b"\x1A\x45\xDF\xA3") {
        si(Tipo::Matroska, "un MKV o WebM")
    } else if en(0, b"fLaC") {
        si(Tipo::Flac, "audio FLAC")
    } else if en(0, b"ID3") || cuadro_mp3(c) {
        si(Tipo::Mp3, "audio MP3")
    } else if matches!(c, [0xFF, b, d, ..] if b & 0xF6 == 0xF0 && d & 0x3C <= 0x30) {
        si(Tipo::Aac, "audio AAC")
    } else if en(0, b"OggS\0") {
        si(Tipo::Ogg, "audio OGG")
    } else if en(
        0,
        b"\x30\x26\xB2\x75\x8E\x66\xCF\x11\xA6\xD9\x00\xAA\x00\x62\xCE\x6C",
    ) {
        si(Tipo::Asf, "vídeo o audio de Windows Media")
    } else if en(0, b"\0\0\x01\xBA") || en(0, b"\0\0\x01\xB3") {
        si(Tipo::Mpeg, "un vídeo MPEG")
    } else if (0..3).all(|i| en(i * 188, b"G")) || (0..3).all(|i| en(4 + i * 192, b"G")) {
        si(Tipo::Ts, "un vídeo TS")
    } else if en(0, b"II*\0") || en(0, b"MM\0*") {
        si(Tipo::Tiff, "una imagen TIFF o RAW")
    } else if en(0, b"IIRO")
        || en(0, b"IIRS")
        || en(0, b"MMOR")
        || en(0, b"IIU\0")
        || en(0, b"FUJIFILMCCD-RAW ")
    {
        si(Tipo::Raw, "una foto RAW")
    } else if en(0, b"\xFF\x0A") || en(0, b"\0\0\0\x0CJXL \r\n\x87\n") {
        si(Tipo::Jxl, "una imagen JPEG XL")
    } else if en(0, b"DDS |\0\0\0") {
        si(Tipo::Dds, "una imagen DDS")
    } else if en(0, b"\0\0\x01\0") && c.get(4).is_some_and(|n| *n > 0) && en(5, b"\0") {
        si(Tipo::Ico, "un icono")
    } else if matches!(c, [b'P', b'1'..=b'6', b' ' | b'\n' | b'\r' | b'\t', ..]) {
        si(Tipo::Pnm, "una imagen PNM")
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
        // Casi todas las cámaras guardan sus RAW como TIFF, y un AAC puede llevar etiquetas.
        Some((Some(Tipo::Tiff), _)) if tipo == Tipo::Raw => Ok(()),
        Some((Some(Tipo::Mp3), _)) if tipo == Tipo::Aac && cabecera.starts_with(b"ID3") => Ok(()),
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
        assert_eq!(tipo("Boda.AVI"), Ok(Tipo::Avi));
        assert_eq!(tipo("IMG_0001.heic"), Ok(Tipo::Heif));
        assert!(tipo("Boda.avi.exe").is_err());
        assert!(tipo("IMG_0001.heic.scr").is_err());
        // Pueden pedir direcciones o ejecutar órdenes.
        for n in [
            "a.asx", "a.wax", "a.wvx", "a.m3u", "a.pls", "a.smi", "a.nsc", "a.swf",
        ] {
            assert!(tipo(n).is_err(), "{n}");
        }
    }

    #[test]
    fn el_contenido_manda() {
        assert!(confirmar(Tipo::Pdf, b"%PDF-1.7 ...").is_ok());
        assert!(confirmar(Tipo::Texto, "año\t1\r\n".as_bytes()).is_ok());
        assert!(confirmar(Tipo::Texto, b"MZ es una sigla").is_ok());
        assert!(confirmar(Tipo::Texto, b"\xFF\xFEh\0o\0").is_ok());
        assert!(confirmar(Tipo::Texto, b"").is_ok());
        assert!(confirmar(Tipo::Mp3, b"\xFF\xFB\x90\x00").is_ok());
        assert!(confirmar(Tipo::Aac, b"\xFF\xF1\x50\x80").is_ok());
        assert!(confirmar(Tipo::Raw, b"II*\0\x08").is_ok());
        assert!(confirmar(Tipo::Mp4, b"\0\0\0\x08wide").is_ok());
        assert!(confirmar(Tipo::Texto, b"P1 es la primera pregunta").is_ok());
        // El índice de la carpeta segura guarda estas posiciones: no pueden cambiar.
        assert_eq!(
            (Tipo::Pdf as u8, Tipo::Comprimido as u8, Tipo::Raw as u8),
            (0, 12, 25)
        );
        for (t, c) in [
            (Tipo::Pdf, &b"MZ\x90\0"[..]),
            (Tipo::Pdf, b"MZ%PDF-1.7"),
            (Tipo::Pdf, b""),
            (Tipo::Png, b"\xFF\xD8\xFF\xE0"),
            (Tipo::Texto, b"MZ\x90\0\x03"),
            (Tipo::Texto, b"hola\0"),
            (Tipo::Jpg, b"<svg>"),
            (Tipo::Avi, b"MZ\x90\0"),
            (Tipo::Avi, b"RIFF\0\0\0\0WAVE"),
            (Tipo::Ts, b"export const a = 1;"),
            (Tipo::Mp4, b"\0\0\0\x18ftypheic"),
            (Tipo::Heif, b"\0\0\0\x18ftypisom"),
            (Tipo::Tiff, b"IIU\0"),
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
