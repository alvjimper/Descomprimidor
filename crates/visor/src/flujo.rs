//! Presenta el archivo prestado a Media Foundation como un `IStream` de solo lectura.
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::sync::{Mutex, MutexGuard};
use windows::Win32::Foundation::{
    E_POINTER, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION,
};
use windows::Win32::System::Com::*;
use windows::core::{Error, HRESULT, Ref, Result, implement};

#[implement(IStream, ISequentialStream)]
pub struct Flujo {
    archivo: File,
    /// Propia: vídeo y audio leen el mismo archivo a la vez por sitios distintos.
    posicion: Mutex<u64>,
}

impl Flujo {
    pub fn nuevo(archivo: File) -> IStream {
        Self {
            archivo,
            posicion: Mutex::new(0),
        }
        .into()
    }
    fn posicion(&self) -> MutexGuard<'_, u64> {
        self.posicion.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[allow(non_snake_case)]
impl ISequentialStream_Impl for Flujo_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, leidos: *mut u32) -> HRESULT {
        if pv.is_null() {
            return E_POINTER;
        }
        // SAFETY: por contrato de `IStream`, `pv` apunta a `cb` bytes escribibles.
        // Se ponen a cero antes de crear la referencia para no exponer datos sin iniciar.
        let destino = unsafe {
            std::ptr::write_bytes(pv.cast::<u8>(), 0, cb as usize);
            std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize)
        };
        let mut pos = self.posicion();
        let mut total = 0;
        while total < destino.len() {
            match self.archivo.seek_read(&mut destino[total..], *pos) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    *pos += n as u64;
                }
                // ERROR_HANDLE_EOF
                Err(e) if e.raw_os_error() == Some(38) => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Error::from(e).code(),
            }
        }
        if !leidos.is_null() {
            // SAFETY: puntero de salida opcional, comprobado.
            unsafe { *leidos = total as u32 };
        }
        if total < destino.len() { S_FALSE } else { S_OK }
    }

    fn Write(&self, _: *const core::ffi::c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

#[allow(non_snake_case)]
impl IStream_Impl for Flujo_Impl {
    fn Seek(&self, mover: i64, origen: STREAM_SEEK, nueva: *mut u64) -> Result<()> {
        let mut pos = self.posicion();
        let base = match origen {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *pos,
            STREAM_SEEK_END => self.archivo.metadata()?.len(),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        *pos = base
            .checked_add_signed(mover)
            .ok_or_else(|| Error::from(STG_E_INVALIDFUNCTION))?;
        if !nueva.is_null() {
            // SAFETY: puntero de salida opcional, comprobado.
            unsafe { *nueva = *pos };
        }
        Ok(())
    }
    fn Stat(&self, estado: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if estado.is_null() {
            return Err(E_POINTER.into());
        }
        let datos = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.archivo.metadata()?.len(),
            grfMode: STGM_READ,
            ..Default::default()
        };
        // SAFETY: por contrato, `estado` apunta a una estructura escribible, quizá sin iniciar.
        unsafe { estado.write(datos) };
        Ok(())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Ok(())
    }
    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn Clone(&self) -> Result<IStream> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
}
