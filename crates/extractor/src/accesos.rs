//! Convierte un número recibido del proceso principal en un archivo utilizable.
use std::fs::File;
use std::os::windows::io::FromRawHandle;

pub fn recibir(numero: u64) -> Option<File> {
    let numero = usize::try_from(numero).ok()?;
    if numero == 0 || numero == usize::MAX {
        return None;
    }
    // SAFETY: el principal acaba de duplicar este acceso para este proceso, que es su
    // único dueño; cada número llega una sola vez y `File` lo cierra al terminar.
    Some(unsafe { File::from_raw_handle(numero as *mut _) })
}
