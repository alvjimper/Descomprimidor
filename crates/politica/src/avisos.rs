//! Nombres que podrían engañar al usuario o ejecutar algo.
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Aviso {
    Ejecutable,
    DobleExtension,
    CaracteresInvisibles,
    TextoInvertido,
}

impl fmt::Display for Aviso {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ejecutable => "puede ejecutar código al abrirlo",
            Self::DobleExtension => "se disfraza de documento con una extensión doble",
            Self::CaracteresInvisibles => "su nombre esconde caracteres invisibles",
            Self::TextoInvertido => "su nombre invierte el texto para aparentar otro tipo",
        })
    }
}

/// Tipos que Windows ejecuta, o que lanzan otras cosas, con un doble clic. También los
/// documentos con macros, y los discos virtuales, que esconden programas sin la marca de
/// Internet.
const EJECUTABLES: &[&str] = &[
    "ade",
    "adp",
    "appcontent-ms",
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "ax",
    "bas",
    "bat",
    "cdxml",
    "chm",
    "cmd",
    "com",
    "cpl",
    "deskthemepack",
    "diagcab",
    "diagcfg",
    "diagpkg",
    "dll",
    "docm",
    "dotm",
    "drv",
    "exe",
    "fxp",
    "gadget",
    "grp",
    "hlp",
    "hta",
    "img",
    "inf",
    "ins",
    "iqy",
    "iso",
    "isp",
    "jar",
    "jnlp",
    "job",
    "js",
    "jse",
    "ksh",
    "library-ms",
    "lnk",
    "mad",
    "maf",
    "mam",
    "maq",
    "mau",
    "mav",
    "maw",
    "mcf",
    "mda",
    "mdb",
    "mde",
    "mdt",
    "mdw",
    "mdz",
    "mht",
    "mhtml",
    "msc",
    "msh",
    "msh1",
    "msh1xml",
    "msh2",
    "msh2xml",
    "mshxml",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "msu",
    "ocx",
    "one",
    "onepkg",
    "ops",
    "oqy",
    "osd",
    "pcd",
    "pif",
    "plg",
    "potm",
    "ppam",
    "ppsm",
    "pptm",
    "prf",
    "prg",
    "ps1",
    "ps1xml",
    "ps2",
    "ps2xml",
    "psc1",
    "psc2",
    "psd1",
    "psm1",
    "py",
    "pyc",
    "pyo",
    "pyw",
    "pyz",
    "pyzw",
    "rdp",
    "reg",
    "rqy",
    "scf",
    "scr",
    "sct",
    "search-connector-ms",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "sh",
    "shb",
    "sldm",
    "slk",
    "sys",
    "theme",
    "themepack",
    "url",
    "vb",
    "vbe",
    "vbp",
    "vbs",
    "vhd",
    "vhdx",
    "vsmacros",
    "vsto",
    "vsw",
    "webpnp",
    "website",
    "ws",
    "wsb",
    "wsc",
    "wsf",
    "wsh",
    "xbap",
    "xla",
    "xlam",
    "xll",
    "xlm",
    "xlsb",
    "xlsm",
    "xltm",
    "xnk",
];

const DOCUMENTOS: &[&str] = &[
    "avi", "bmp", "csv", "doc", "docx", "flac", "gif", "htm", "html", "jpeg", "jpg", "json", "log",
    "md", "mkv", "mov", "mp3", "mp4", "odt", "pdf", "png", "ppt", "pptx", "rar", "rtf", "svg",
    "txt", "wav", "webm", "webp", "xls", "xlsx", "xml", "zip", "7z", "3gp", "aac", "arw", "avif",
    "cr2", "cr3", "dds", "divx", "dng", "heic", "heif", "ico", "jfif", "jxl", "m2ts", "m4a", "m4v",
    "mpeg", "mpg", "mts", "nef", "ogg", "opus", "orf", "raf", "rw2", "tif", "tiff", "ts", "vob",
    "wma", "wmv",
];

fn esta(lista: &[&str], ext: &str) -> bool {
    lista.contains(&ext.trim().to_lowercase().as_str())
}

pub fn avisos(partes: &[String]) -> Vec<Aviso> {
    let mut lista = Vec::new();
    let Some(nombre) = partes.last() else {
        return lista;
    };
    // Para mirar la extensión se ignoran los caracteres que no se ven.
    let visible: String = nombre
        .chars()
        .filter(|c| !invisible(*c) && !inversor(*c))
        .collect();
    let mut trozos = visible.rsplit('.');
    let ultima = trozos.next().unwrap_or_default();
    if visible.contains('.') && esta(EJECUTABLES, ultima) {
        lista.push(Aviso::Ejecutable);
        if trozos.next().is_some_and(|p| esta(DOCUMENTOS, p)) {
            lista.push(Aviso::DobleExtension);
        }
    }
    let ruta = partes.join("/");
    let mut anterior = ' ';
    let escondido = ruta.chars().any(|c| {
        // Estos dos unen letras en algunos idiomas y emojis: ahí son legítimos.
        let union = matches!(c, '\u{200C}' | '\u{200D}') && !anterior.is_ascii();
        anterior = c;
        invisible(c) && !union
    });
    if escondido {
        lista.push(Aviso::CaracteresInvisibles);
    }
    if ruta.chars().any(inversor) {
        lista.push(Aviso::TextoInvertido);
    }
    lista
}

/// Nombre para enseñar en pantalla: lo que no se ve se muestra como código, para que
/// el propio nombre no engañe en la lista.
pub fn visible(nombre: &str) -> String {
    let mut s = String::with_capacity(nombre.len());
    for c in nombre.chars() {
        if inversor(c) || invisible(c) || c.is_control() {
            s.push_str(&format!("[U+{:04X}]", c as u32));
        } else {
            s.push(c);
        }
    }
    s
}

fn inversor(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn invisible(c: char) -> bool {
    matches!(c,
        '\u{7F}'..='\u{9F}' | '\u{AD}' | '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
        | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200D}' | '\u{2028}' | '\u{2029}'
        | '\u{2060}'..='\u{2065}' | '\u{206A}'..='\u{206F}' | '\u{2800}' | '\u{3164}' | '\u{FEFF}'
        | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn muestra_lo_escondido() {
        assert_eq!(visible("a\u{202E}fdp.exe"), "a[U+202E]fdp.exe");
        assert_eq!(visible("año 子.txt"), "año 子.txt");
    }

    #[test]
    fn detecta_nombres_enganosos() {
        use Aviso::*;
        for (n, esperado) in [
            ("informe.pdf", vec![]),
            ("foto.de.verano.jpg", vec![]),
            ("exe", vec![]),
            ("copia.tar.gz", vec![]),
            ("familia👨‍👩‍👧.jpg", vec![]),
            ("programa.exe", vec![Ejecutable]),
            ("cuentas.xlsm", vec![Ejecutable]),
            ("disco.iso", vec![Ejecutable]),
            ("equipo.rdp", vec![Ejecutable]),
            ("informe.docx", vec![]),
            ("programa.v2.EXE", vec![Ejecutable]),
            ("factura.pdf.exe", vec![Ejecutable, DobleExtension]),
            ("factura.pdf        .scr", vec![Ejecutable, DobleExtension]),
            (
                "factura.pdf.e\u{200B}xe",
                vec![Ejecutable, DobleExtension, CaracteresInvisibles],
            ),
            ("fac\u{202E}fdp.exe", vec![Ejecutable, TextoInvertido]),
            ("in\u{200D}forme.pdf", vec![CaracteresInvisibles]),
        ] {
            assert_eq!(avisos(&[n.to_owned()]), esperado, "{n:?}");
        }
    }
}
