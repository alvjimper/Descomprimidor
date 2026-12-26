//! Reglas de seguridad puras: no leen archivos ni conocen formatos.
#![forbid(unsafe_code)]

mod avisos;
mod nombres;
mod tipos;

pub use avisos::{Aviso, avisos, visible};
pub use nombres::{Motivo, clave, ruta_segura};
pub use tipos::{Bloqueo, CABECERA, Tipo, confirmar, por_contenido, por_nombre, texto_visible};

use std::time::Duration;

/// Límites ajustables. Se aplican a los bytes reales, no a los declarados.
#[derive(Debug, Clone, Copy)]
pub struct Limites {
    pub total: u64,
    pub elementos: u32,
    /// Bytes extraídos por cada byte del comprimido, a partir de `ratio_desde`.
    pub ratio: u64,
    pub ratio_desde: u64,
    /// Comprimidos dentro de comprimidos.
    pub nivel: u8,
    pub memoria: usize,
    /// Espacio que siempre queda libre en el disco.
    pub reserva: u64,
    /// Tiempo máximo que el extractor puede pasar sin avanzar.
    pub silencio: Duration,
}

impl Default for Limites {
    fn default() -> Self {
        Self {
            total: 50 << 30,
            elementos: 200_000,
            ratio: 1000,
            ratio_desde: 100 << 20,
            nivel: 3,
            memoria: 2 << 30,
            reserva: 2 << 30,
            silencio: Duration::from_secs(60),
        }
    }
}

impl Limites {
    /// Máximo de bytes que puede producir un comprimido de este tamaño.
    pub fn maximo(&self, comprimido: u64) -> u64 {
        self.total
            .min(comprimido.saturating_mul(self.ratio).max(self.ratio_desde))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn el_maximo_combina_total_y_ratio() {
        let l = Limites::default();
        assert_eq!(l.maximo(10), 100 << 20);
        assert_eq!(l.maximo(1 << 20), 1000 << 20);
        assert_eq!(l.maximo(u64::MAX), 50 << 30);
    }
}
