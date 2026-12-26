//! JPG, PNG, GIF, WebP, BMP, TIFF, ICO, PNM, DDS y JPEG XL, con animaciones en GIF y WebP.
use crate::accesos::Lienzo;
use crate::raw::Previa;
use crate::{Resultado, orden, responder};
use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frames, ImageDecoder, ImageError, ImageFormat, ImageReader,
    Limits, RgbaImage, imageops,
};
use jxl_oxide::integration::JxlDecoder;
use protocolo::{Audio, Fallo, Medios, Orden, Respuesta};
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek};

/// Los móviles con más resolución hacen fotos de 200 megapíxeles.
const PIXELES_MAX: u64 = 205_000_000;
const MEMORIA_MAX: u64 = 600 << 20;
/// Nunca se enseña nada con más lado: lo que sobra se quita al abrir, y así ocupa poco
/// y el zoom responde enseguida.
const LADO_UTIL: u32 = 4096;

fn fallo(e: ImageError) -> Fallo {
    match e {
        ImageError::Limits(_) => Fallo::ImagenDemasiadoGrande,
        _ => Fallo::ArchivoNoValido,
    }
}

fn limites() -> Limits {
    let mut l = Limits::default();
    l.max_alloc = Some(MEMORIA_MAX);
    l
}

fn cabe(d: &impl ImageDecoder) -> Resultado<()> {
    let (w, h) = d.dimensions();
    if u64::from(w) * u64::from(h) > PIXELES_MAX {
        return Err(Fallo::ImagenDemasiadoGrande);
    }
    Ok(())
}

fn lector(archivo: &File) -> Resultado<BufReader<File>> {
    let mut a = archivo.try_clone().map_err(|_| Fallo::ArchivoNoValido)?;
    a.rewind().map_err(|_| Fallo::ArchivoNoValido)?;
    Ok(BufReader::new(a))
}

/// `None` si la imagen no está animada.
fn animacion(archivo: &File, formato: ImageFormat) -> Resultado<Option<Frames<'static>>> {
    Ok(match formato {
        ImageFormat::Gif => {
            let mut d = GifDecoder::new(lector(archivo)?).map_err(fallo)?;
            cabe(&d)?;
            d.set_limits(limites()).map_err(fallo)?;
            Some(d.into_frames())
        }
        ImageFormat::WebP => {
            let mut d = WebPDecoder::new(lector(archivo)?).map_err(fallo)?;
            cabe(&d)?;
            d.set_limits(limites()).map_err(fallo)?;
            d.has_animation().then(|| d.into_frames())
        }
        _ => None,
    })
}

fn entera(mut r: ImageReader<impl BufRead + Seek>) -> Resultado<RgbaImage> {
    r.limits(limites());
    decodificar(r.into_decoder().map_err(fallo)?)
}

fn decodificar(mut d: impl ImageDecoder) -> Resultado<RgbaImage> {
    cabe(&d)?;
    let giro = d.orientation().unwrap_or(Orientation::NoTransforms);
    let mut i = DynamicImage::from_decoder(d).map_err(fallo)?;
    if i.width() > LADO_UTIL || i.height() > LADO_UTIL {
        i = i.thumbnail(LADO_UTIL, LADO_UTIL);
    }
    i.apply_orientation(giro);
    Ok(i.into_rgba8())
}

/// Encaja sin deformar ni agrandar, sobre fondo blanco.
fn dibujar(i: &RgbaImage, lienzo: &mut Lienzo, max: (u32, u32), t: u64) -> Resultado<Respuesta> {
    let (w, h) = i.dimensions();
    if w == 0 || h == 0 {
        return Err(Fallo::ArchivoNoValido);
    }
    let escala = (f64::from(max.0) / f64::from(w))
        .min(f64::from(max.1) / f64::from(h))
        .min(1.0);
    let medida = |v: u32, m: u32| ((f64::from(v) * escala).round() as u32).clamp(1, m.max(1));
    let (ancho, alto) = (medida(w, max.0), medida(h, max.1));
    let menor;
    let i = if (ancho, alto) == (w, h) {
        i
    } else {
        menor = imageops::thumbnail(i, ancho, alto);
        &menor
    };
    let destino = lienzo
        .imagen(ancho, alto)
        .ok_or(Fallo::ImagenDemasiadoGrande)?;
    for (d, o) in destino.as_chunks_mut::<4>().0.iter_mut().zip(i.pixels()) {
        let [r, g, b, a] = o.0;
        let sobre =
            |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
        *d = [sobre(b), sobre(g), sobre(r), 255];
    }
    Ok(Respuesta::Imagen {
        ancho,
        alto,
        tiempo_ms: t,
    })
}

/// `FF 0A`, o la caja con la que empiezan los demás JPEG XL.
fn es_jxl(inicio: &[u8]) -> bool {
    inicio.starts_with(b"\xFF\x0A") || inicio.starts_with(b"\0\0\0\x0CJXL \r\n\x87\n")
}

/// La vista previa de una foto RAW.
pub fn ensenar(p: Previa, lienzo: &mut Lienzo) -> Resultado<()> {
    let jpg = ImageReader::with_format(Cursor::new(p.jpg), ImageFormat::Jpeg);
    let mut i = DynamicImage::ImageRgba8(entera(jpg)?);
    i.apply_orientation(p.giro);
    fija(&i.into_rgba8(), lienzo)
}

fn fija(i: &RgbaImage, lienzo: &mut Lienzo) -> Resultado<()> {
    let listo = Respuesta::Listo {
        paginas: 1,
        medios: None,
    };
    if responder(Ok(listo)).is_err() {
        return Ok(());
    }
    while let Ok(o) = orden() {
        let r = match o {
            Orden::Pagina {
                indice: 0,
                ancho,
                alto,
            } => dibujar(i, lienzo, (ancho, alto), 0),
            _ => Err(Fallo::OrdenInvalida),
        };
        if responder(r).is_err() {
            break;
        }
    }
    Ok(())
}

pub fn atender(archivo: File, lienzo: &mut Lienzo) -> Resultado<()> {
    let mut inicio = [0; 32];
    let n = lector(&archivo)?
        .read(&mut inicio)
        .map_err(|_| Fallo::ArchivoNoValido)?;
    if es_jxl(&inicio[..n]) {
        let d = JxlDecoder::new(lector(&archivo)?).map_err(fallo)?;
        return fija(&decodificar(d)?, lienzo);
    }
    let formato = image::guess_format(&inicio[..n]).map_err(|_| Fallo::ArchivoNoValido)?;
    if !matches!(
        formato,
        ImageFormat::Jpeg
            | ImageFormat::Png
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Tiff
            | ImageFormat::Ico
            | ImageFormat::Pnm
            | ImageFormat::Dds
    ) {
        return Err(Fallo::ArchivoNoValido);
    }
    let quieta = entera(ImageReader::with_format(lector(&archivo)?, formato))?;
    let animada = match animacion(&archivo, formato)? {
        Some(mut f) => f.nth(1).is_some_and(|f| f.is_ok()),
        None => false,
    };
    let medios = animada.then_some(Medios {
        duracion_ms: 0,
        video: true,
        falta_codec_video: false,
        audio: Audio::No,
    });
    if responder(Ok(Respuesta::Listo { paginas: 1, medios })).is_err() {
        return Ok(());
    }
    let mut cuadros: Option<Frames> = None;
    let mut t = 0u64;
    while let Ok(o) = orden() {
        let r = match o {
            Orden::Pagina {
                indice: 0,
                ancho,
                alto,
            } => dibujar(&quieta, lienzo, (ancho, alto), 0),
            Orden::Fotograma if animada => {
                if cuadros.is_none() {
                    t = 0;
                    cuadros = animacion(&archivo, formato)?;
                }
                match cuadros.as_mut().and_then(Iterator::next) {
                    Some(Ok(c)) => {
                        let (n, d) = c.delay().numer_denom_ms();
                        let r = dibujar(c.buffer(), lienzo, (LADO_UTIL, LADO_UTIL), t);
                        // Como los navegadores: lo casi instantáneo dura 100 ms.
                        let ms = u64::from(n / d.max(1));
                        t += if ms < 20 { 100 } else { ms };
                        r
                    }
                    // Si se estropea a mitad, se enseña lo que haya hasta ahí.
                    Some(Err(_)) | None => {
                        cuadros = None;
                        Ok(Respuesta::Fin)
                    }
                }
            }
            _ => Err(Fallo::OrdenInvalida),
        };
        if responder(r).is_err() {
            break;
        }
    }
    Ok(())
}
