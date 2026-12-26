//! El móvil graba tumbado y apunta en el archivo cómo enderezarlo.

const HILOS: usize = 4;

/// Gira a la derecha 90, 180 o 270 grados una imagen de 4 bytes por punto.
/// `None` si las medidas no cuadran con los datos.
pub fn girar(
    origen: &[u8],
    ancho: usize,
    alto: usize,
    giro: u32,
    destino: &mut [u8],
) -> Option<()> {
    let bytes = ancho.checked_mul(alto)?.checked_mul(4)?;
    if bytes == 0 || origen.len() != bytes || destino.len() != bytes {
        return None;
    }
    let o = origen.as_chunks::<4>().0;
    let nuevo = if giro % 180 == 90 { alto } else { ancho };
    let filas = destino.len() / (nuevo * 4);
    // Para imágenes pequeñas no compensa arrancar hilos.
    let hilos = if bytes < 2 << 20 { 1 } else { HILOS };
    let banda = filas.div_ceil(hilos).max(1);
    // Por cuadros, para no saltar por toda la memoria con cada punto.
    const CUADRO: usize = 32;
    let trozo = |primera: usize, d: &mut [u8]| {
        for (b, filas) in d.chunks_mut(CUADRO * nuevo * 4).enumerate() {
            for desde in (0..nuevo).step_by(CUADRO) {
                for (n, fila) in filas.chunks_exact_mut(nuevo * 4).enumerate() {
                    let y = primera + b * CUADRO + n;
                    let hasta = (desde + CUADRO).min(nuevo);
                    let trozo = &mut fila.as_chunks_mut::<4>().0[desde..hasta];
                    for (x, d) in (desde..).zip(trozo) {
                        *d = o[match giro {
                            90 => (alto - 1 - x) * ancho + y,
                            180 => (alto - 1 - y) * ancho + (ancho - 1 - x),
                            _ => x * ancho + (ancho - 1 - y),
                        }];
                    }
                }
            }
        }
    };
    std::thread::scope(|s| {
        for (i, d) in destino.chunks_mut(banda * nuevo * 4).enumerate() {
            let trozo = &trozo;
            if hilos == 1 {
                trozo(i * banda, d);
            } else {
                s.spawn(move || trozo(i * banda, d));
            }
        }
    });
    Some(())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn gira_hacia_la_derecha() {
        // Grande, para pasar también por varios hilos.
        for (w, h) in [(6, 4), (1200, 800)] {
            let mut o = vec![0; w * h * 4];
            o[0] = 255;
            for (giro, x, y) in [(90, h - 1, 0), (180, w - 1, h - 1), (270, 0, w - 1)] {
                let nuevo = if giro == 180 { w } else { h };
                let mut d = vec![0; o.len()];
                girar(&o, w, h, giro, &mut d).unwrap();
                let i = d.iter().position(|b| *b == 255);
                assert_eq!(i, Some((y * nuevo + x) * 4), "{giro}");
            }
        }
    }

    #[test]
    fn rechaza_medidas_que_no_cuadran() {
        let mut d = [0; 16];
        assert!(girar(&[0; 16], 3, 2, 90, &mut d).is_none());
        assert!(girar(&[0; 16], 0, 0, 90, &mut d).is_none());
        assert!(girar(&[0; 16], usize::MAX, 2, 90, &mut d).is_none());
    }
}
