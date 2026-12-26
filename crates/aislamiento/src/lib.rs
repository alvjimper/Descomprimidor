//! La «jaula»: lanza un proceso en un AppContainer sin permisos, dentro de un
//! Job Object, y comprueba que ambos están activos antes de dejarlo arrancar.
//!
//! Regla principal: si cualquier paso falla, el proceso se destruye sin haber
//! ejecutado nada. No existe ninguna vía para continuar sin aislamiento.
#![cfg(windows)]

mod jaula;
mod memoria;
mod propio;

#[cfg(feature = "fallos-de-prueba")]
pub use jaula::FalloProvocado;
pub use jaula::{
    Config, ErrorJaula, Jaula, MITIGACIONES, MITIGACIONES_2, PERMISOS_DE_MEDIOS, lanzar,
};
pub use memoria::MemoriaCompartida;
pub use propio::protegerse;

/// Mitigaciones de Windows, con los valores de `winbase.h`.
pub mod mitigacion {
    pub const DEP: u64 = 0x01;
    pub const REUBICAR_IMAGENES: u64 = 1 << 8;
    pub const CERRAR_SI_MONTON_CORRUPTO: u64 = 1 << 12;
    pub const ASLR_ASCENDENTE: u64 = 1 << 16;
    pub const ASLR_ALTA_ENTROPIA: u64 = 1 << 20;
    pub const COMPROBAR_ACCESOS: u64 = 1 << 24;
    pub const SIN_WIN32K: u64 = 1 << 28;
    pub const SIN_PUNTOS_DE_EXTENSION: u64 = 1 << 32;
    pub const SIN_CODIGO_DINAMICO: u64 = 1 << 36;
    pub const SOLO_SALTOS_VALIDOS: u64 = 1 << 40;
    pub const SIN_FUENTES_AJENAS: u64 = 1 << 48;
    pub const SIN_DLL_REMOTAS: u64 = 1 << 52;
    pub const SIN_DLL_POCO_FIABLES: u64 = 1 << 56;
    pub const PREFERIR_SYSTEM32: u64 = 1 << 60;
}
