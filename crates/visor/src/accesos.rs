//! Convierte los números recibidos del proceso principal en accesos utilizables.
use protocolo::bytes_imagen;
use std::fs::File;
use std::os::windows::io::FromRawHandle;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile};

/// Memoria compartida en la que se dibuja. Dura lo mismo que el proceso.
pub struct Lienzo(&'static mut [u8]);

// Cada programa que incluye este módulo usa solo una parte.
#[allow(dead_code)]
impl Lienzo {
    pub fn nuevo(zona: &'static mut [u8]) -> Self {
        Self(zona)
    }

    pub fn bytes(&mut self, n: usize) -> Option<&mut [u8]> {
        self.0.get_mut(..n)
    }

    pub fn todo(&mut self) -> &mut [u8] {
        self.0
    }

    /// Zona exacta para una imagen BGRA de esas medidas, si cabe.
    pub fn imagen(&mut self, ancho: u32, alto: u32) -> Option<&mut [u8]> {
        let bytes = bytes_imagen(ancho, alto, self.0.len())?;
        self.0.get_mut(..bytes)
    }
}

pub fn recibir(archivo: u64, memoria: u64, capacidad: u32) -> Option<(File, Lienzo)> {
    let (archivo, memoria) = (
        HANDLE(archivo as usize as *mut _),
        HANDLE(memoria as usize as *mut _),
    );
    if archivo.is_invalid() || memoria.is_invalid() || capacidad == 0 {
        return None;
    }
    // SAFETY: el principal acaba de duplicar ambos accesos para este proceso, que es
    // su único dueño; esta función se llama una vez. Si `capacidad` no fuera
    // correcta, `MapViewOfFile` fallaría. La vista nunca se libera, así que la
    // referencia es válida hasta el final, y dentro de este proceso es la única.
    // El principal solo lee la memoria, y copia los bytes sin crear referencias.
    unsafe {
        let archivo = File::from_raw_handle(archivo.0);
        let MEMORY_MAPPED_VIEW_ADDRESS { Value: vista } =
            MapViewOfFile(memoria, FILE_MAP_WRITE, 0, 0, capacidad as usize);
        let _ = CloseHandle(memoria);
        if vista.is_null() {
            return None;
        }
        let lienzo = std::slice::from_raw_parts_mut(vista.cast::<u8>(), capacidad as usize);
        Some((archivo, Lienzo(lienzo)))
    }
}
