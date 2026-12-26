//! Registro, accesos directos y mensajes. Todo el código `unsafe` del instalador está aquí.
use std::io;
use std::path::Path;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface};

const TITULO: &str = "Descomprimidor";

fn mensaje(texto: &str, estilo: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: las dos cadenas terminan en cero y viven durante la llamada.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(texto),
            &HSTRING::from(TITULO),
            estilo | MB_SETFOREGROUND,
        )
    }
}
pub fn preguntar(texto: &str) -> bool {
    mensaje(texto, MB_YESNO | MB_ICONQUESTION) == IDYES
}
/// Como `preguntar`, pero lo que sale marcado es «No».
pub fn preguntar_con_cuidado(texto: &str) -> bool {
    mensaje(texto, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
}
pub fn avisar(texto: &str) {
    mensaje(texto, MB_OK | MB_ICONINFORMATION);
}
pub fn error(texto: &str) {
    mensaje(texto, MB_OK | MB_ICONERROR);
}

/// Escribe en el registro, solo en la parte del usuario actual. Un `nombre` vacío es el
/// valor principal de la clave.
pub fn registrar(clave: &str, nombre: &str, valor: &str) -> io::Result<()> {
    let datos: Vec<u16> = valor.encode_utf16().chain([0]).collect();
    // SAFETY: cadenas terminadas en cero; se pasa el tamaño exacto, en bytes, de `datos`.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(clave),
            &HSTRING::from(nombre),
            REG_SZ.0,
            Some(datos.as_ptr().cast()),
            size_of_val(datos.as_slice()) as u32,
        )
    }
    .ok()?;
    Ok(())
}
pub fn registrar_numero(clave: &str, nombre: &str, valor: u32) -> io::Result<()> {
    // SAFETY: como arriba, con un número de 4 bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(clave),
            &HSTRING::from(nombre),
            REG_DWORD.0,
            Some((&raw const valor).cast()),
            size_of::<u32>() as u32,
        )
    }
    .ok()?;
    Ok(())
}
/// Borra una clave del usuario con todo lo que contiene. Que no exista también vale.
pub fn olvidar(clave: &str) -> io::Result<()> {
    // SAFETY: cadena válida durante la llamada.
    let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(clave)) };
    if r != ERROR_FILE_NOT_FOUND {
        r.ok()?;
    }
    Ok(())
}
/// Borra un solo valor, sin tocar los de otros programas.
pub fn olvidar_valor(clave: &str, nombre: &str) -> io::Result<()> {
    // SAFETY: cadenas válidas durante la llamada.
    let r = unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(clave),
            &HSTRING::from(nombre),
        )
    };
    if r != ERROR_FILE_NOT_FOUND {
        r.ok()?;
    }
    Ok(())
}

/// Avisa al Explorador de que han cambiado los programas de «Abrir con».
pub fn refrescar() {
    // SAFETY: este aviso no lleva datos.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

pub fn acceso_directo(sitio: &Path, programa: &Path, texto: &str) -> io::Result<()> {
    // SAFETY: COM se inicia en este hilo, que vive hasta el final del programa. Las cadenas
    // viven durante cada llamada y los objetos se sueltan solos.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let enlace: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        enlace.SetPath(&HSTRING::from(programa))?;
        enlace.SetDescription(&HSTRING::from(texto))?;
        if let Some(c) = programa.parent() {
            enlace.SetWorkingDirectory(&HSTRING::from(c))?;
        }
        enlace
            .cast::<IPersistFile>()?
            .Save(&HSTRING::from(sitio), true)?;
    }
    Ok(())
}
