//! Da a PDFium las letras de Windows que un PDF usa sin incluirlas. Las lee como archivos
//! de `Windows\Fonts`, sin pasar por el sistema gráfico, que esta jaula tiene cerrado.
use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::path::PathBuf;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

const NEGRITA: usize = 1;
const CURSIVA: usize = 2;

/// Principio del nombre, y archivos: normal, negrita, cursiva y ambas.
const CONOCIDAS: &[(&str, [&str; 4])] = &[
    (
        "arial",
        ["arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"],
    ),
    ("arialblack", ["ariblk.ttf"; 4]),
    ("bahnschrift", ["bahnschrift.ttf"; 4]),
    (
        "calibri",
        [
            "calibri.ttf",
            "calibrib.ttf",
            "calibrii.ttf",
            "calibriz.ttf",
        ],
    ),
    (
        "cambria",
        [
            "cambria.ttc",
            "cambriab.ttf",
            "cambriai.ttf",
            "cambriaz.ttf",
        ],
    ),
    (
        "candara",
        [
            "Candara.ttf",
            "Candarab.ttf",
            "Candarai.ttf",
            "Candaraz.ttf",
        ],
    ),
    (
        "comicsans",
        ["comic.ttf", "comicbd.ttf", "comici.ttf", "comicz.ttf"],
    ),
    (
        "consolas",
        [
            "consola.ttf",
            "consolab.ttf",
            "consolai.ttf",
            "consolaz.ttf",
        ],
    ),
    (
        "constantia",
        [
            "constan.ttf",
            "constanb.ttf",
            "constani.ttf",
            "constanz.ttf",
        ],
    ),
    (
        "corbel",
        ["corbel.ttf", "corbelb.ttf", "corbeli.ttf", "corbelz.ttf"],
    ),
    (
        "couriernew",
        ["cour.ttf", "courbd.ttf", "couri.ttf", "courbi.ttf"],
    ),
    (
        "franklingothic",
        ["framd.ttf", "framd.ttf", "framdit.ttf", "framdit.ttf"],
    ),
    (
        "georgia",
        [
            "georgia.ttf",
            "georgiab.ttf",
            "georgiai.ttf",
            "georgiaz.ttf",
        ],
    ),
    ("impact", ["impact.ttf"; 4]),
    ("lucidaconsole", ["lucon.ttf"; 4]),
    ("lucidasans", ["l_10646.ttf"; 4]),
    (
        "palatino",
        ["pala.ttf", "palab.ttf", "palai.ttf", "palabi.ttf"],
    ),
    (
        "segoeui",
        [
            "segoeui.ttf",
            "segoeuib.ttf",
            "segoeuii.ttf",
            "segoeuiz.ttf",
        ],
    ),
    ("segoeuisymbol", ["seguisym.ttf"; 4]),
    (
        "tahoma",
        ["tahoma.ttf", "tahomabd.ttf", "tahoma.ttf", "tahomabd.ttf"],
    ),
    (
        "timesnewroman",
        ["times.ttf", "timesbd.ttf", "timesi.ttf", "timesbi.ttf"],
    ),
    (
        "trebuchet",
        ["trebuc.ttf", "trebucbd.ttf", "trebucit.ttf", "trebucbi.ttf"],
    ),
    (
        "verdana",
        [
            "verdana.ttf",
            "verdanab.ttf",
            "verdanai.ttf",
            "verdanaz.ttf",
        ],
    ),
    ("webdings", ["webdings.ttf"; 4]),
    ("wingdings", ["wingding.ttf"; 4]),
];

/// Por escritura, según el número con que Windows la identifica.
fn por_escritura(charset: c_int) -> Option<[&'static str; 4]> {
    Some(match charset {
        128 => ["msgothic.ttc", "YuGothB.ttc", "msgothic.ttc", "YuGothB.ttc"],
        129 => ["malgun.ttf", "malgunbd.ttf", "malgun.ttf", "malgunbd.ttf"],
        134 => ["simsun.ttc", "msyhbd.ttc", "simsun.ttc", "msyhbd.ttc"],
        136 => ["msjh.ttc", "msjhbd.ttc", "msjh.ttc", "msjhbd.ttc"],
        222 => [
            "LeelawUI.ttf",
            "LeelaUIb.ttf",
            "LeelawUI.ttf",
            "LeelaUIb.ttf",
        ],
        // Turco, vietnamita, griego, hebreo, árabe, báltico, ruso y centroeuropeo.
        161..=163 | 177 | 178 | 186 | 204 | 238 => {
            ["arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"]
        }
        _ => return None,
    })
}

struct Letra {
    datos: Vec<u8>,
    /// Dónde empieza dentro del archivo: los .ttc traen varias y se usa la primera.
    inicio: usize,
    nombre: String,
    charset: c_int,
}

fn u32_en(d: &[u8], i: usize) -> Option<u32> {
    let b = d.get(i..i.checked_add(4)?)?;
    Some(u32::from_be_bytes(b.try_into().ok()?))
}

impl Letra {
    fn leer(archivo: &str, nombre: String, charset: c_int) -> Option<Self> {
        let raiz = PathBuf::from(std::env::var_os("SystemRoot")?);
        let datos = std::fs::read(raiz.join("Fonts").join(archivo)).ok()?;
        let inicio = if datos.starts_with(b"ttcf") {
            u32_en(&datos, 12)? as usize
        } else {
            0
        };
        (inicio < datos.len()).then_some(Self {
            datos,
            inicio,
            nombre,
            charset,
        })
    }

    /// Una parte del archivo. Cero pide la letra entera y «ttcf», el .ttc entero.
    fn tabla(&self, cual: u32) -> Option<&[u8]> {
        let d = &self.datos;
        match cual {
            0 => d.get(self.inicio..),
            0x7474_6366 => d.starts_with(b"ttcf").then_some(d),
            _ => {
                let n = u32_en(d, self.inicio + 4)? >> 16;
                (0..n as usize).find_map(|i| {
                    let f = self.inicio + 12 + i * 16;
                    (u32_en(d, f)? == cual).then_some(())?;
                    let (desde, largo) = (u32_en(d, f + 8)? as usize, u32_en(d, f + 12)? as usize);
                    d.get(desde..desde.checked_add(largo)?)
                })
            }
        }
    }
}

/// `pedido` lo escribe el PDF: solo se compara, y solo con letras y números.
fn elegir(pedido: &str, peso: c_int, cursiva: bool, charset: c_int) -> Option<Letra> {
    let n: String = pedido
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(64)
        .collect();
    // Las clásicas de los PDF, con su equivalente en Windows.
    let n = [
        ("helvetica", "arial"),
        ("courier", "couriernew"),
        ("times", "timesnewroman"),
    ]
    .iter()
    .find(|(c, w)| n.starts_with(c) && !n.starts_with(w))
    .map_or(n.clone(), |(c, w)| n.replacen(c, w, 1));
    let mut estilo = 0;
    if peso >= 600 || n.contains("bold") {
        estilo |= NEGRITA;
    }
    if cursiva || n.contains("italic") || n.contains("oblique") {
        estilo |= CURSIVA;
    }
    let por_nombre = CONOCIDAS
        .iter()
        .filter(|(c, _)| n.starts_with(c))
        .max_by_key(|(c, _)| c.len())
        .map(|(_, f)| *f);
    let de_escritura = por_escritura(charset);
    // Las letras latinas no traen caracteres chinos, japoneses ni coreanos.
    let oriental = matches!(charset, 128 | 129 | 134 | 136);
    let f = if oriental {
        de_escritura
    } else {
        por_nombre.or(de_escritura)
    }?;
    [f[estilo], f[0]]
        .iter()
        .find_map(|a| Letra::leer(a, pedido.to_owned(), charset))
}

/// `FPDF_SYSFONTINFO` de `fpdf_sysfontinfo.h`.
#[repr(C)]
struct Info {
    version: c_int,
    release: Option<unsafe extern "C" fn(*mut Info)>,
    /// Con la versión 2, PDFium no lo usa: pregunta directamente por cada letra.
    enum_fonts: Option<unsafe extern "C" fn(*mut Info, *mut c_void)>,
    map_font: unsafe extern "C" fn(
        *mut Info,
        c_int,
        c_int,
        c_int,
        c_int,
        *const c_char,
        *mut c_int,
    ) -> *mut Letra,
    get_font: Option<unsafe extern "C" fn(*mut Info, *const c_char) -> *mut Letra>,
    get_font_data: unsafe extern "C" fn(*mut Info, *const Letra, c_uint, *mut u8, u32) -> u32,
    get_face_name: unsafe extern "C" fn(*mut Info, *const Letra, *mut u8, u32) -> u32,
    get_font_charset: unsafe extern "C" fn(*mut Info, *const Letra) -> c_int,
    delete_font: unsafe extern "C" fn(*mut Info, *mut Letra),
}

unsafe extern "C" fn buscar(
    _: *mut Info,
    peso: c_int,
    cursiva: c_int,
    charset: c_int,
    _: c_int,
    nombre: *const c_char,
    _: *mut c_int,
) -> *mut Letra {
    let nombre = if nombre.is_null() {
        String::new()
    } else {
        // SAFETY: por contrato, PDFium pasa un texto acabado en cero.
        unsafe { CStr::from_ptr(nombre) }
            .to_string_lossy()
            .into_owned()
    };
    elegir(&nombre, peso, cursiva != 0, charset)
        .map_or(std::ptr::null_mut(), |l| Box::into_raw(Box::new(l)))
}

/// Entrega `origen` si cabe. Siempre devuelve lo que ocupa.
///
/// # Safety
/// `destino` es nulo o apunta a `sitio` bytes escribibles.
unsafe fn entregar(origen: &[u8], destino: *mut u8, sitio: u32) -> u32 {
    if !destino.is_null() && sitio as usize >= origen.len() {
        // SAFETY: cabe, y las dos zonas son de dueños distintos.
        unsafe { std::ptr::copy_nonoverlapping(origen.as_ptr(), destino, origen.len()) };
    }
    u32::try_from(origen.len()).unwrap_or(0)
}

unsafe extern "C" fn datos(
    _: *mut Info,
    l: *const Letra,
    tabla: c_uint,
    destino: *mut u8,
    sitio: u32,
) -> u32 {
    // SAFETY: PDFium devuelve un puntero dado por `buscar` y aún no borrado, y un destino
    // con `sitio` bytes.
    unsafe {
        l.as_ref()
            .and_then(|l| l.tabla(tabla))
            .map_or(0, |t| entregar(t, destino, sitio))
    }
}

unsafe extern "C" fn nombre(_: *mut Info, l: *const Letra, destino: *mut u8, sitio: u32) -> u32 {
    // SAFETY: igual que en `datos`.
    unsafe {
        l.as_ref().map_or(0, |l| {
            let mut n = l.nombre.clone().into_bytes();
            n.push(0);
            entregar(&n, destino, sitio)
        })
    }
}

unsafe extern "C" fn escritura(_: *mut Info, l: *const Letra) -> c_int {
    // SAFETY: igual que en `datos`.
    unsafe { l.as_ref() }.map_or(0, |l| l.charset)
}

unsafe extern "C" fn soltar(_: *mut Info, l: *mut Letra) {
    if !l.is_null() {
        // SAFETY: viene de `Box::into_raw` en `buscar`, y PDFium lo borra una sola vez.
        drop(unsafe { Box::from_raw(l) });
    }
}

/// Se llama una vez, con PDFium ya iniciado.
pub fn preparar() -> Option<()> {
    let info = Box::new(Info {
        version: 2,
        release: None,
        enum_fonts: None,
        map_font: buscar,
        get_font: None,
        get_font_data: datos,
        get_face_name: nombre,
        get_font_charset: escritura,
        delete_font: soltar,
    });
    // SAFETY: `pdfium.dll` sigue cargada hasta el final. La función recibe un puntero a
    // esta estructura, que nunca se libera, y su firma es la de `fpdf_sysfontinfo.h`.
    unsafe {
        let dll = GetModuleHandleW(w!("pdfium.dll")).ok()?;
        let f = GetProcAddress(dll, s!("FPDF_SetSystemFontInfo"))?;
        let f: unsafe extern "C" fn(*mut Info) = std::mem::transmute(f);
        f(Box::leak(info));
    }
    Some(())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn elige_por_nombre_estilo_y_escritura() {
        let l = |n, p, c, e| elegir(n, p, c, e).map(|l| (l.datos.len(), l.inicio));
        let archivo = |a| Letra::leer(a, String::new(), 0).map(|l| (l.datos.len(), l.inicio));
        assert!(archivo("arial.ttf").is_some());
        assert_eq!(l("Calibri,Bold", 400, false, 0), archivo("calibrib.ttf"));
        assert_eq!(l("Arial Black", 400, false, 0), archivo("ariblk.ttf"));
        assert_eq!(l("Verdana", 700, true, 0), archivo("verdanaz.ttf"));
        assert_eq!(l("Helvetica-Bold", 400, false, 0), archivo("arialbd.ttf"));
        assert_eq!(l("Courier", 400, false, 0), archivo("cour.ttf"));
        assert_eq!(l("Rara", 400, false, 204), archivo("arial.ttf"));
        assert_eq!(l("Rara", 400, false, 0), None);
        assert_eq!(l("..\\..\\win.ini", 400, false, 0), None);
        let j = elegir("MS-Gothic", 400, false, 128).unwrap();
        assert!(j.inicio > 0 && j.tabla(0x7474_6366).is_some());
        assert_eq!(j.tabla(0).unwrap().len(), j.datos.len() - j.inicio);
        assert!(j.tabla(u32::from_be_bytes(*b"head")).unwrap().len() >= 54);
        assert!(j.tabla(1).is_none());
    }
}
