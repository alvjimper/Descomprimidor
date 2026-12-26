//! Visor de PDF, imágenes y texto. Vive en la jaula más estricta, sin acceso al sistema
//! gráfico de Windows, y atiende un solo archivo, que recibe ya abierto.
#![windows_subsystem = "windows"]

#[path = "../../visor/src/accesos.rs"]
mod accesos;
mod imagen;
mod letras;
mod pdf;
mod raw;
mod texto;

use protocolo::{Fallo, Motor, Orden};
use protocolo::{Respuesta, enviar, recibir};
use std::io;
use std::io::Seek;

type Resultado<T> = Result<T, Fallo>;

fn orden() -> io::Result<Orden> {
    recibir(&mut io::stdin())
}
fn responder(r: Resultado<Respuesta>) -> io::Result<()> {
    let r = r.unwrap_or_else(|fallo| Respuesta::Error { fallo, codigo: 0 });
    enviar(&mut io::stdout(), &r)
}

fn atender() -> Resultado<()> {
    let Ok(Orden::Abrir {
        motor,
        archivo,
        memoria,
        capacidad,
        clave,
    }) = orden()
    else {
        return Err(Fallo::OrdenInvalida);
    };
    let (mut archivo, mut lienzo) =
        accesos::recibir(archivo, memoria, capacidad).ok_or(Fallo::OrdenInvalida)?;
    archivo.rewind().map_err(|_| Fallo::ArchivoNoValido)?;
    match motor {
        Motor::Pdf => pdf::atender(archivo, clave.as_ref(), &mut lienzo),
        Motor::Imagen => imagen::atender(archivo, &mut lienzo),
        Motor::Texto => texto::atender(archivo, &mut lienzo),
        Motor::Raw => imagen::ensenar(raw::vista_previa(archivo)?, &mut lienzo),
        // Los atiende `visor`.
        Motor::Video | Motor::Sonido | Motor::Foto => Err(Fallo::OrdenInvalida),
    }
}

fn main() {
    // Un fallo inesperado cierra el visor sin dejar informes con el contenido.
    std::panic::set_hook(Box::new(|_| std::process::exit(3)));
    if let Err(f) = atender() {
        let _ = responder(Err(f));
    }
}
