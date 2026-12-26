//! Refuerzo del proceso principal, que no puede vivir en la jaula.
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::Threading::{ProcessImageLoadPolicy, SetProcessMitigationPolicy};

/// Sin DLL de la red, sin DLL poco fiables y con las de Windows por delante de cualquier otra.
static SOLO_DLL_FIABLES: u32 = 0b111;

/// Desde aquí, este proceso solo carga DLL fiables. No sustituye a la jaula: `false` si
/// Windows no lo admite, y la app sigue siendo igual de estricta con los archivos.
pub fn protegerse() -> bool {
    // Si algo falla, Windows no debe preparar ni enviar un informe con la memoria dentro. Lo
    // heredan los procesos de la jaula.
    // SAFETY: solo cambia una opción de este proceso.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX)
    };
    // SAFETY: esta política ocupa un u32 de indicadores, que vive durante la llamada.
    unsafe {
        SetProcessMitigationPolicy(
            ProcessImageLoadPolicy,
            (&raw const SOLO_DLL_FIABLES).cast(),
            size_of::<u32>(),
        )
    }
    .is_ok()
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessMitigationPolicy};

    #[test]
    fn queda_activa() {
        assert!(protegerse());
        let mut v = 0u32;
        // SAFETY: igual que arriba, con un u32 de salida.
        unsafe {
            GetProcessMitigationPolicy(
                GetCurrentProcess(),
                ProcessImageLoadPolicy,
                (&raw mut v).cast(),
                size_of::<u32>(),
            )
        }
        .unwrap();
        assert_eq!(v & SOLO_DLL_FIABLES, SOLO_DLL_FIABLES);
    }
}
