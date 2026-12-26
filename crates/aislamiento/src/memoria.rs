use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::*;
use windows::core::{Error, PCWSTR, Result};

/// Memoria sin nombre que el visor rellena con píxeles y el principal copia.
pub struct MemoriaCompartida {
    seccion: OwnedHandle,
    vista: MEMORY_MAPPED_VIEW_ADDRESS,
    capacidad: usize,
}

// SAFETY: la vista pertenece solo a este valor y no depende del hilo que la creó.
unsafe impl Send for MemoriaCompartida {}

impl MemoriaCompartida {
    pub fn crear(capacidad: u32) -> Result<Self> {
        // SAFETY: se pide memoria anónima, sin nombre; el resultado se comprueba y
        // pasa a un propietario único que lo cerrará.
        let seccion = unsafe {
            let h = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                capacidad,
                PCWSTR::null(),
            )?;
            OwnedHandle::from_raw_handle(h.0)
        };
        // SAFETY: `seccion` está viva. El principal solo la abre para leer.
        let vista = unsafe {
            MapViewOfFile(
                HANDLE(seccion.as_raw_handle()),
                FILE_MAP_READ,
                0,
                0,
                capacidad as usize,
            )
        };
        if vista.Value.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self {
            seccion,
            vista,
            capacidad: capacidad as usize,
        })
    }

    pub fn capacidad(&self) -> usize {
        self.capacidad
    }

    pub(crate) fn acceso(&self) -> HANDLE {
        HANDLE(self.seccion.as_raw_handle())
    }

    /// Copia los primeros `bytes`. Se copia porque el visor podría cambiarlos
    /// mientras se leen; a partir de aquí se trabaja con una versión estable.
    pub fn copiar(&self, bytes: usize) -> Option<Vec<u8>> {
        if bytes > self.capacidad {
            return None;
        }
        let mut copia = Vec::<u8>::with_capacity(bytes);
        // SAFETY: el rango cabe en la vista (comprobado) y en `copia`. No se crea
        // ninguna referencia a la memoria compartida: solo se copian bytes, y
        // cualquier valor es un `u8` válido aunque el visor escriba a la vez.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.vista.Value.cast::<u8>().cast_const(),
                copia.as_mut_ptr(),
                bytes,
            );
            copia.set_len(bytes);
        }
        Some(copia)
    }
}

impl Drop for MemoriaCompartida {
    fn drop(&mut self) {
        // SAFETY: la vista se creó en `crear` y se libera una sola vez.
        let _ = unsafe { UnmapViewOfFile(self.vista) };
    }
}
