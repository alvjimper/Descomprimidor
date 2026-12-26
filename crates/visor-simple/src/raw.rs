//! Fotos sin revelar. No se revelan: se enseña la vista previa en JPG que las cámaras
//! guardan dentro, buscándola por su firma, que sirve para todas las marcas.
use crate::Resultado;
use image::metadata::Orientation;
use protocolo::Fallo;
use std::fs::File;
use std::io::Read;

const RAW_MAX: u64 = 400 << 20;
/// Con más candidatas que estas, el archivo no es una foto.
const CANDIDATAS_MAX: usize = 256;

pub struct Previa {
    pub jpg: Vec<u8>,
    pub giro: Orientation,
}

/// La mayor de las que lleva.
pub fn vista_previa(archivo: File) -> Resultado<Previa> {
    let mut d = Vec::new();
    archivo
        .take(RAW_MAX + 1)
        .read_to_end(&mut d)
        .map_err(|_| Fallo::ArchivoNoValido)?;
    if d.len() as u64 > RAW_MAX {
        return Err(Fallo::ImagenDemasiadoGrande);
    }
    let desde = d
        .windows(3)
        .enumerate()
        .filter(|(_, v)| *v == b"\xFF\xD8\xFF")
        .map(|(i, _)| i)
        .take(CANDIDATAS_MAX)
        .filter_map(|i| Some((puntos(&d[i..])?, i)))
        .max_by_key(|(p, i)| (*p, std::cmp::Reverse(*i)))
        .ok_or(Fallo::SinVistaPrevia)?
        .1;
    // Casi todas empiezan como un TIFF, que dice cómo estaba girada la cámara.
    let giro = Orientation::from_exif_chunk(&d[..d.len().min(1 << 16)]);
    d.drain(..desde);
    Ok(Previa {
        jpg: d,
        giro: giro.unwrap_or(Orientation::NoTransforms),
    })
}

/// Puntos de un JPG, leyendo solo sus cabeceras. `None` si no es de los que se enseñan: los
/// datos del sensor también pueden ir en una variante sin pérdidas.
fn puntos(d: &[u8]) -> Option<u64> {
    let mut i = 2;
    loop {
        let [0xFF, marca, a, b] = *d.get(i..i + 4)? else {
            return None;
        };
        match marca {
            0xC0..=0xC2 => {
                let c = d.get(i + 4..i + 10)?;
                let dos = |i: usize| u64::from(u16::from_be_bytes([c[i], c[i + 1]]));
                // Ocho bits por color, y en color o en grises.
                return (c[0] == 8 && matches!(c[5], 1 | 3))
                    .then_some(dos(1) * dos(3))
                    .filter(|p| *p > 0);
            }
            0xC4 | 0xDB | 0xDD | 0xE0..=0xEF | 0xFE => {
                i += 2 + usize::from(u16::from_be_bytes([a, b]).max(2));
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn jpg(marca: u8, alto: u8, ancho: u8) -> Vec<u8> {
        let mut d = b"\xFF\xD8\xFF\xE0\0\x04ab\xFF".to_vec();
        d.extend([marca, 0, 11, 8, 0, alto, 0, ancho, 3, 1, 0x11, 0]);
        d
    }

    #[test]
    fn mide_sin_fiarse() {
        assert_eq!(puntos(&jpg(0xC0, 20, 30)), Some(600));
        // Sin pérdidas, sin medidas, cortado y basura.
        assert_eq!(puntos(&jpg(0xC3, 20, 30)), None);
        assert_eq!(puntos(&jpg(0xC0, 0, 30)), None);
        assert_eq!(puntos(&jpg(0xC0, 20, 30)[..12]), None);
        assert_eq!(puntos(b"\xFF\xD8\xFF\x00\0\0\0\0\0\0"), None);
    }
}
