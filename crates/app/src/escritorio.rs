//! Averigua en qué carpeta del Explorador está el ratón. Solo pregunta; no abre ni mueve nada.
//! Todo el código `unsafe` de la app está aquí.
#![allow(unsafe_code)]
use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PWSTR, w};

/// `None` si no hay una carpeta normal debajo.
pub fn carpeta_bajo_el_raton() -> Option<PathBuf> {
    let mut p = POINT::default();
    // SAFETY: `p` es una variable propia; las ventanas se consultan por su identificador,
    // y si alguna ya no existe estas funciones devuelven un valor nulo.
    let ventana = unsafe {
        GetCursorPos(&mut p).ok()?;
        GetAncestor(WindowFromPoint(p), GA_ROOT)
    };
    carpeta_de(ventana)
}

pub fn carpeta_de(ventana: HWND) -> Option<PathBuf> {
    let mut clase = [0u16; 64];
    // SAFETY: el búfer es propio y Windows recibe su tamaño real.
    let n = unsafe { GetClassNameW(ventana, &mut clase) };
    let ruta = match String::from_utf16_lossy(&clase[..n as usize]).as_str() {
        "Progman" | "WorkerW" => escritorio()?,
        "CabinetWClass" => explorador(ventana)?,
        _ => return None,
    };
    (ruta.is_absolute() && ruta.is_dir()).then_some(ruta)
}

/// Copia y libera un texto que reservó Windows.
fn tomar(t: PWSTR) -> Option<PathBuf> {
    // SAFETY: `t` viene de una función que terminó bien y no se vuelve a usar.
    let s = unsafe {
        let s = t.to_string().ok();
        CoTaskMemFree(Some(t.0.cast()));
        s
    };
    s.filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn escritorio() -> Option<PathBuf> {
    // SAFETY: solo devuelve un texto, que `tomar` libera.
    tomar(unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }.ok()?)
}

fn explorador(ventana: HWND) -> Option<PathBuf> {
    // SAFETY: COM ya está iniciado en el hilo de la ventana; si no lo estuviera, la primera
    // llamada fallaría. Los objetos se sueltan solos y la lista de elementos se libera una vez.
    unsafe {
        // Cada pestaña del Explorador es una ventana hija; la visible es la primera.
        let pestana = FindWindowExW(Some(ventana), None, w!("ShellTabWindowClass"), None).ok();
        let todas: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        for i in 0..todas.Count().ok()? {
            let Ok(una) = todas.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(servicios) = una.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(marco) = servicios.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
                continue;
            };
            let Ok(suya) = marco.GetWindow() else {
                continue;
            };
            if pestana.map_or(GetAncestor(suya, GA_ROOT) != ventana, |p| p != suya) {
                continue;
            }
            let vista: IFolderView = marco.QueryActiveShellView().ok()?.cast().ok()?;
            let carpeta: IPersistFolder2 = vista.GetFolder().ok()?;
            let lista: *mut ITEMIDLIST = carpeta.GetCurFolder().ok()?;
            let ruta = SHGetNameFromIDList(lista, SIGDN_FILESYSPATH);
            CoTaskMemFree(Some(lista.cast()));
            return tomar(ruta.ok()?);
        }
    }
    None
}

/// Para las pruebas: ventanas del Explorador abiertas.
pub fn exploradores() -> Vec<HWND> {
    let (mut v, mut ultima) = (Vec::new(), None);
    // SAFETY: solo recorre ventanas por su clase; el texto es constante.
    while let Ok(w) = unsafe { FindWindowExW(None, ultima, w!("CabinetWClass"), None) } {
        v.push(w);
        ultima = Some(w);
        if v.len() > 500 {
            break;
        }
    }
    v
}

/// Para las pruebas: pide a una ventana que se cierre.
pub fn cerrar_ventana(ventana: HWND) {
    // SAFETY: mensaje sin punteros; si la ventana ya no existe, falla sin más.
    let _ = unsafe { PostMessageW(Some(ventana), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}
