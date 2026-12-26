//! Texto por trozos, para que un registro enorme no ocupe memoria.
use crate::accesos::Lienzo;
use crate::{Resultado, orden, responder};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use protocolo::{Fallo, Orden, Respuesta};
use std::fs::File;
use std::os::windows::fs::FileExt;

const TROZO: usize = 256 << 10;

fn leer(archivo: &File, desde: u64) -> Resultado<Vec<u8>> {
    let mut v = vec![0; TROZO];
    let mut n = 0;
    while n < TROZO {
        match archivo.seek_read(&mut v[n..], desde + n as u64) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(e) if e.raw_os_error() == Some(38) => break,
            Err(_) => return Err(Fallo::ArchivoNoValido),
        }
    }
    v.truncate(n);
    Ok(v)
}

/// Bytes del principio de un carácter que quedó cortado al final.
fn cortado(datos: &[u8], cod: &'static Encoding) -> usize {
    let n = datos.len();
    if cod == UTF_8 {
        for atras in 1..=n.min(3) {
            let b = datos[n - atras];
            let largo = match b {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                0x80..=0xBF => continue,
                _ => return 0,
            };
            return if largo > atras { atras } else { 0 };
        }
        0
    } else if cod == UTF_16LE || cod == UTF_16BE {
        let impar = n % 2;
        let par = n - impar;
        let alto = par >= 2 && {
            let b = if cod == UTF_16LE { par - 1 } else { par - 2 };
            matches!(datos[b], 0xD8..=0xDB)
        };
        impar + if alto { 2 } else { 0 }
    } else {
        0
    }
}

fn codificacion(datos: &[u8]) -> (&'static Encoding, usize) {
    if let Some(e) = Encoding::for_bom(datos) {
        return e;
    }
    let entero = &datos[..datos.len() - cortado(datos, UTF_8)];
    if std::str::from_utf8(entero).is_ok() {
        (UTF_8, 0)
    } else {
        (WINDOWS_1252, 0)
    }
}

pub fn atender(archivo: File, lienzo: &mut Lienzo) -> Resultado<()> {
    let total = archivo
        .metadata()
        .map_err(|_| Fallo::ArchivoNoValido)?
        .len();
    let (cod, bom) = codificacion(&leer(&archivo, 0)?);
    let listo = Respuesta::Listo {
        paginas: 1,
        medios: None,
    };
    if responder(Ok(listo)).is_err() {
        return Ok(());
    }
    while let Ok(Orden::Leer { desde }) = orden() {
        if responder(trozo(&archivo, lienzo, cod, desde.max(bom as u64), total)).is_err() {
            break;
        }
    }
    Ok(())
}

fn trozo(
    archivo: &File,
    lienzo: &mut Lienzo,
    cod: &'static Encoding,
    desde: u64,
    total: u64,
) -> Resultado<Respuesta> {
    let mut datos = leer(archivo, desde.min(total))?;
    let hasta = desde + datos.len() as u64;
    let fin = hasta >= total;
    let sobra = if fin { 0 } else { cortado(&datos, cod) };
    datos.truncate(datos.len() - sobra);
    let (texto, _) = cod.decode_without_bom_handling(&datos);
    lienzo
        .bytes(texto.len())
        .ok_or(Fallo::OrdenInvalida)?
        .copy_from_slice(texto.as_bytes());
    Ok(Respuesta::Texto {
        bytes: texto.len() as u32,
        siguiente: hasta - sobra as u64,
        fin,
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn no_parte_caracteres() {
        assert_eq!(cortado("añ".as_bytes(), UTF_8), 0);
        assert_eq!(cortado(&"añ".as_bytes()[..2], UTF_8), 1);
        assert_eq!(cortado(&"😀".as_bytes()[..3], UTF_8), 3);
        assert_eq!(cortado(&[0x3D, 0xD8, 0x00], UTF_16LE), 3);
        assert_eq!(cortado(&[0xD8, 0x3D], UTF_16BE), 2);
    }

    #[test]
    fn reconoce_la_codificacion() {
        assert_eq!(codificacion("año".as_bytes()), (UTF_8, 0));
        assert_eq!(codificacion(b"a\xF1o"), (WINDOWS_1252, 0));
        assert_eq!(codificacion(b"\xFF\xFEa\0"), (UTF_16LE, 2));
    }
}
