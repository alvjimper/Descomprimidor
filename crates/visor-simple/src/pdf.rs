//! PDF mediante PDFium, compilado sin JavaScript ni formularios XFA.
use crate::accesos::Lienzo;
use crate::{Resultado, letras, orden, responder};
use pdfium_render::prelude::*;
use protocolo::extractor::Secreto;
use protocolo::{Fallo, Orden, Respuesta, ZONA_MAX, ZONAS_MAX, bytes_imagen};
use std::fs::File;

pub fn atender(archivo: File, clave: Option<&Secreto>, lienzo: &mut Lienzo) -> Resultado<()> {
    let no_disponible = Fallo::MotorNoDisponible;
    // Ruta completa junto al programa: nunca se busca la DLL en otro sitio.
    let dll = std::env::current_exe()
        .map_err(|_| no_disponible)?
        .with_file_name("pdfium.dll");
    let pdfium = Pdfium::new(Pdfium::bind_to_library(dll).map_err(|_| no_disponible)?);
    letras::preparar().ok_or(no_disponible)?;
    let documento = pdfium
        .load_pdf_from_reader(archivo, clave.map(Secreto::revelar))
        .map_err(|e| match e {
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
                if clave.is_some() {
                    Fallo::ClaveIncorrecta
                } else {
                    Fallo::ConClave
                }
            }
            _ => Fallo::ArchivoNoValido,
        })?;
    let total = documento.pages().len();
    if total <= 0 {
        return Err(Fallo::ArchivoNoValido);
    }
    let respuesta = Respuesta::Listo {
        paginas: u32::try_from(total).unwrap_or(0),
        medios: None,
    };
    if responder(Ok(respuesta)).is_err() {
        return Ok(());
    }

    while let Ok(orden) = orden() {
        let respuesta = match orden {
            Orden::Pagina {
                indice,
                ancho,
                alto,
            } => dibujar(&documento, lienzo, indice, ancho, alto),
            Orden::Buscar { indice, texto } => buscar(&documento, indice, &texto),
            _ => break,
        };
        if responder(respuesta).is_err() {
            break;
        }
    }
    Ok(())
}

fn dibujar(
    documento: &PdfDocument,
    lienzo: &mut Lienzo,
    indice: u32,
    ancho: u32,
    alto: u32,
) -> Resultado<Respuesta> {
    let grande = Fallo::ImagenDemasiadoGrande;
    let danado = Fallo::ArchivoNoValido;
    bytes_imagen(ancho, alto, usize::MAX).ok_or(grande)?;
    let indice = i32::try_from(indice).map_err(|_| Fallo::OrdenInvalida)?;
    let pagina = documento.pages().get(indice).map_err(|_| danado)?;

    // Encaja la página en el espacio pedido sin deformarla.
    let (pw, ph) = (pagina.width().value, pagina.height().value);
    if !(pw.is_finite() && ph.is_finite() && pw > 0.0 && ph > 0.0) {
        return Err(danado);
    }
    let escala = (ancho as f32 / pw).min(alto as f32 / ph);
    let medida = |v: f32, max: u32| ((v * escala).round() as u32).clamp(1, max);
    let (ancho, alto) = (medida(pw, ancho), medida(ph, alto));

    let ajustes = PdfRenderConfig::new()
        .set_target_size(ancho as i32, alto as i32)
        .render_form_data(false)
        .set_reverse_byte_order(false); // BGRA, como promete el protocolo
    let mapa = pagina.render_with_config(&ajustes).map_err(|_| danado)?;
    let (ancho, alto) = (mapa.width() as u32, mapa.height() as u32);
    let destino = lienzo.imagen(ancho, alto).ok_or(grande)?;
    let datos = mapa.as_raw_bytes();
    if datos.len() != destino.len() {
        return Err(danado);
    }
    destino.copy_from_slice(&datos);
    Ok(Respuesta::Imagen {
        ancho,
        alto,
        tiempo_ms: 0,
    })
}

/// Dónde aparece el texto en una página, sin distinguir mayúsculas.
fn buscar(documento: &PdfDocument, indice: u32, texto: &str) -> Resultado<Respuesta> {
    let danado = |_| Fallo::ArchivoNoValido;
    let indice = i32::try_from(indice).map_err(|_| Fallo::OrdenInvalida)?;
    let pagina = documento.pages().get(indice).map_err(danado)?;
    let contenido = pagina.text().map_err(danado)?;
    let busqueda = contenido
        .search(texto, &PdfSearchOptions::new())
        .map_err(danado)?;
    // Las posiciones se piden a PDFium en píxeles, así tiene en cuenta el giro de la página.
    let lado = i32::from(ZONA_MAX);
    let ajustes = PdfRenderConfig::new().set_fixed_size(lado, lado);
    let mut zonas = Vec::new();
    for hallazgo in busqueda.iter(PdfSearchDirection::SearchForward) {
        for trozo in hallazgo.iter() {
            let b = trozo.bounds();
            let punto = |x, y| pagina.points_to_pixels(x, y, &ajustes).map_err(danado);
            let (x1, y1) = punto(b.left(), b.top())?;
            let (x2, y2) = punto(b.right(), b.bottom())?;
            let v = |n: i32| n.clamp(0, lado) as u16;
            zonas.push([v(x1.min(x2)), v(y1.min(y2)), v(x1.max(x2)), v(y1.max(y2))]);
            if zonas.len() == ZONAS_MAX {
                return Ok(Respuesta::Zonas(zonas));
            }
        }
    }
    Ok(Respuesta::Zonas(zonas))
}
