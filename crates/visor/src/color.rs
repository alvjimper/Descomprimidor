//! Pasa las imágenes de vídeo (NV12: un plano de luz y otro de color) a puntos BGRA,
//! repartiendo el trabajo entre núcleos. También reduce las enormes y endereza las giradas.
use protocolo::bytes_imagen;

/// Lado máximo que se entrega; un vídeo 8K sale a la mitad.
const LADO_UTIL: u32 = 4096;
const HILOS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matriz {
    Bt601,
    Bt709,
    Bt2020,
}

/// Cómo es cada imagen. Los números vienen del archivo: aquí se comprueban todos.
#[derive(Debug, Clone, Copy)]
pub struct Forma {
    /// Bytes por fila.
    pub paso: usize,
    pub alto_total: usize,
    /// Zona visible.
    pub x: usize,
    pub y: usize,
    pub ancho: u32,
    pub alto: u32,
    pub matriz: Matriz,
    /// La luz va de 0 a 255 en vez de 16 a 235.
    pub completo: bool,
    /// Grados que hay que girarla hacia la derecha: 0, 90, 180 o 270.
    pub giro: u32,
}

impl Forma {
    fn reducir(&self) -> u32 {
        self.ancho.max(self.alto).div_ceil(LADO_UTIL).max(1)
    }
    /// Medidas antes de girar.
    fn sin_girar(&self) -> (u32, u32) {
        let r = self.reducir();
        (self.ancho / r, self.alto / r)
    }
    /// Medidas de lo que se entrega.
    pub fn medidas(&self) -> (u32, u32) {
        let (w, h) = self.sin_girar();
        if self.giro % 180 == 90 {
            (h, w)
        } else {
            (w, h)
        }
    }
}

/// Multiplicadores en 1/256: luz, rojo por V, verde por U, verde por V y azul por U.
fn multiplicadores(m: Matriz, completo: bool) -> [i32; 5] {
    match (m, completo) {
        (Matriz::Bt601, false) => [298, 409, -100, -208, 516],
        (Matriz::Bt709, false) => [298, 459, -55, -136, 541],
        (Matriz::Bt2020, false) => [298, 430, -48, -166, 548],
        (Matriz::Bt601, true) => [256, 359, -88, -183, 454],
        (Matriz::Bt709, true) => [256, 403, -48, -120, 475],
        (Matriz::Bt2020, true) => [256, 377, -42, -146, 482],
    }
}

/// Reparte `destino` en bandas de filas enteras. `f` recibe la primera fila de su banda.
fn por_bandas(destino: &mut [u8], fila: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    let filas = destino.len() / fila;
    // Para imágenes pequeñas no compensa arrancar hilos.
    let hilos = if destino.len() < 2 << 20 { 1 } else { HILOS };
    let banda = filas.div_ceil(hilos).max(1);
    if hilos == 1 {
        return f(0, destino);
    }
    std::thread::scope(|s| {
        for (i, d) in destino.chunks_mut(banda * fila).enumerate() {
            let f = &f;
            s.spawn(move || f(i * banda, d));
        }
    });
}

/// `None` si las medidas no cuadran con los datos o con el sitio que hay.
pub fn pintar(nv12: &[u8], f: &Forma, destino: &mut [u8], aparte: &mut Vec<u8>) -> Option<()> {
    let (ancho, alto) = f.sin_girar();
    let bytes = bytes_imagen(ancho, alto, usize::MAX)?;
    let luz = f.paso.checked_mul(f.alto_total)?;
    let todo = luz.checked_add(f.paso.checked_mul(f.alto_total.div_ceil(2))?)?;
    if destino.len() != bytes
        || nv12.len() < todo
        || f.x.checked_add(f.ancho as usize)? > f.paso
        || f.y.checked_add(f.alto as usize)? > f.alto_total
    {
        return None;
    }
    let (luz, color) = nv12.split_at(luz);
    if f.giro == 0 {
        convertir(luz, color, f, destino, ancho as usize);
        return Some(());
    }
    aparte.resize(bytes, 0);
    convertir(luz, color, f, aparte, ancho as usize);
    girar(aparte, ancho as usize, alto as usize, f.giro, destino);
    Some(())
}

fn convertir(luz: &[u8], color: &[u8], f: &Forma, destino: &mut [u8], ancho: usize) {
    let [ky, rv, gu, gv, bu] = multiplicadores(f.matriz, f.completo);
    let negro = if f.completo { 0 } else { 16 };
    let r = f.reducir() as usize;
    let punto = |d: &mut [u8; 4], y: i32, u: i32, v: i32| {
        let y = (y - negro) * ky + 128;
        let (u, v) = (u - 128, v - 128);
        let c = |n: i32| (n >> 8).clamp(0, 255) as u8;
        *d = [c(y + bu * u), c(y + gu * u + gv * v), c(y + rv * v), 255];
    };
    por_bandas(destino, ancho * 4, |primera, banda| {
        for (n, fila) in banda.chunks_exact_mut(ancho * 4).enumerate() {
            let y = f.y + (primera + n) * r;
            let l = &luz[y * f.paso + f.x..][..ancho * r];
            // El color va a la mitad de resolución, en parejas U y V.
            let c = &color[(y / 2) * f.paso..][..f.paso];
            let puntos = fila.as_chunks_mut::<4>().0;
            if r == 1 && f.x.is_multiple_of(2) {
                let pares = c[f.x..].as_chunks::<2>().0;
                for ((d, l), uv) in puntos.chunks_mut(2).zip(l.chunks(2)).zip(pares) {
                    for (d, l) in d.iter_mut().zip(l) {
                        punto(d, i32::from(*l), i32::from(uv[0]), i32::from(uv[1]));
                    }
                }
            } else {
                for (i, (d, l)) in puntos.iter_mut().zip(l.chunks_exact(r)).enumerate() {
                    let suma: i32 = l.iter().map(|v| i32::from(*v)).sum();
                    let j = (f.x + i * r) / 2 * 2;
                    let uv = |k: usize| c.get(j + k).map_or(128, |v| i32::from(*v));
                    punto(d, suma / r as i32, uv(0), uv(1));
                }
            }
        }
    });
}

/// Igual, con imágenes que Windows ya ha pasado a BGRA.
pub fn pintar_bgra(
    bgra: &[u8],
    f: &Forma,
    del_reves: bool,
    destino: &mut [u8],
    aparte: &mut Vec<u8>,
) -> Option<()> {
    let (ancho, alto) = f.sin_girar();
    let bytes = bytes_imagen(ancho, alto, usize::MAX)?;
    if destino.len() != bytes
        || bgra.len() < f.paso.checked_mul(f.alto_total)?
        || f.x.checked_add(f.ancho as usize)?.checked_mul(4)? > f.paso
        || f.y.checked_add(f.alto as usize)? > f.alto_total
    {
        return None;
    }
    let r = f.reducir() as usize;
    let a: &mut [u8] = if f.giro == 0 {
        &mut *destino
    } else {
        aparte.resize(bytes, 0);
        aparte
    };
    por_bandas(a, ancho as usize * 4, |primera, banda| {
        for (n, fila) in banda.chunks_exact_mut(ancho as usize * 4).enumerate() {
            let y = f.y + (primera + n) * r;
            let y = if del_reves { f.alto_total - 1 - y } else { y };
            let o = &bgra[y * f.paso + f.x * 4..][..ancho as usize * r * 4];
            for (d, o) in fila
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(o.as_chunks::<4>().0.iter().step_by(r))
            {
                *d = *o;
            }
        }
    });
    if f.giro != 0 {
        girar(aparte, ancho as usize, alto as usize, f.giro, destino);
    }
    Some(())
}

fn girar(origen: &[u8], ancho: usize, alto: usize, giro: u32, destino: &mut [u8]) {
    let o = origen.as_chunks::<4>().0;
    let nuevo = if giro % 180 == 90 { alto } else { ancho };
    por_bandas(destino, nuevo * 4, |primera, banda| {
        // Por cuadros, para no saltar por toda la memoria con cada punto.
        const CUADRO: usize = 32;
        for (b, filas) in banda.chunks_mut(CUADRO * nuevo * 4).enumerate() {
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
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn forma(ancho: u32, alto: u32) -> Forma {
        Forma {
            paso: ancho as usize + 6,
            alto_total: alto as usize + 2,
            x: 2,
            y: 2,
            ancho,
            alto,
            matriz: Matriz::Bt601,
            completo: false,
            giro: 0,
        }
    }
    /// Un punto blanco arriba a la izquierda sobre negro.
    fn datos(f: &Forma) -> Vec<u8> {
        let mut d = vec![16; f.paso * f.alto_total];
        d[f.y * f.paso + f.x] = 235;
        d.resize(d.len() + f.paso * f.alto_total.div_ceil(2), 128);
        d
    }

    #[test]
    fn gira_hacia_la_derecha() {
        // Grande, para pasar también por varios hilos.
        for (w, h) in [(6, 4), (1200, 800)] {
            for (giro, x, y) in [
                (0, 0, 0),
                (90, h - 1, 0),
                (180, w - 1, h - 1),
                (270, 0, w - 1),
            ] {
                let f = Forma {
                    giro,
                    ..forma(w, h)
                };
                let (nw, nh) = f.medidas();
                let mut d = vec![0; (nw * nh * 4) as usize];
                pintar(&datos(&f), &f, &mut d, &mut Vec::new()).unwrap();
                let blancos: Vec<usize> = d
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p[0] > 200)
                    .map(|(i, _)| i)
                    .collect();
                assert_eq!(blancos, [(y * nw + x) as usize], "{giro}");
            }
        }
    }

    #[test]
    fn colores_conocidos() {
        let mut d = [0; 4];
        let mut f = Forma {
            paso: 2,
            alto_total: 2,
            x: 0,
            y: 0,
            ancho: 1,
            alto: 1,
            ..forma(1, 1)
        };
        // Rojo puro en BT.601 y en BT.709.
        pintar(&[81, 0, 0, 0, 90, 240], &f, &mut d, &mut Vec::new()).unwrap();
        assert!(d[2] > 250 && d[0] < 5 && d[1] < 5, "{d:?}");
        f.matriz = Matriz::Bt709;
        pintar(&[63, 0, 0, 0, 102, 240], &f, &mut d, &mut Vec::new()).unwrap();
        assert!(d[2] > 250 && d[0] < 5 && d[1] < 5, "{d:?}");
    }

    #[test]
    fn reduce_lo_enorme_y_rechaza_lo_imposible() {
        assert_eq!(forma(7680, 4320).medidas(), (3840, 2160));
        assert_eq!(forma(4096, 4096).medidas(), (4096, 4096));
        let f = forma(5000, 40);
        let mut d = vec![0; 2500 * 20 * 4];
        assert!(pintar(&datos(&f), &f, &mut d, &mut Vec::new()).is_some());
        let f = forma(6, 4);
        let (bien, mut d) = (datos(&f), vec![0; 96]);
        assert!(pintar(&bien[1..], &f, &mut d, &mut Vec::new()).is_none());
        assert!(pintar(&bien, &f, &mut d[4..], &mut Vec::new()).is_none());
        for malo in [
            Forma { x: 9, ..f },
            Forma { y: usize::MAX, ..f },
            Forma {
                paso: usize::MAX,
                ..f
            },
            Forma { alto_total: 3, ..f },
            Forma { ancho: 0, ..f },
        ] {
            assert!(
                pintar(&bien, &malo, &mut d, &mut Vec::new()).is_none(),
                "{malo:?}"
            );
        }
    }
}
