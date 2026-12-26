//! Visor de vídeo, sonido y fotos HEIC y AVIF. Vive en la jaula estricta, sin ningún permiso
//! ni acceso al sistema gráfico o al sonido de Windows, y atiende un solo archivo, que recibe
//! ya abierto. Deja en memoria compartida imágenes y sonido ya convertidos.
#![windows_subsystem = "windows"]

mod accesos;
mod giro;
mod motor;

use accesos::Lienzo;
use motor::{Archivo, Que};
use protocolo::{Fallo, Motor, Orden, Respuesta, enviar, recibir};
use std::io;

fn atender() -> Result<(), Fallo> {
    let Ok(Orden::Abrir {
        motor,
        archivo,
        memoria,
        capacidad,
        ..
    }) = recibir(&mut io::stdin())
    else {
        return Err(Fallo::OrdenInvalida);
    };
    let que = match motor {
        Motor::Video => Que::Video,
        Motor::Sonido => Que::Sonido,
        Motor::Foto => Que::Foto,
        // Los atiende `visor-simple`.
        Motor::Pdf | Motor::Imagen | Motor::Raw | Motor::Texto => return Err(Fallo::OrdenInvalida),
    };
    let (archivo, mut lienzo) =
        accesos::recibir(archivo, memoria, capacidad).ok_or(Fallo::OrdenInvalida)?;
    let (mut a, medios) = Archivo::abrir(archivo, que)?;
    let listo = Respuesta::Listo {
        paginas: 1,
        medios: (que != Que::Foto).then_some(medios),
    };
    if enviar(&mut io::stdout(), &listo).is_err() {
        return Ok(());
    }
    while let Ok(o) = recibir(&mut io::stdin()) {
        let r = responder(&mut a, que, &o, &mut lienzo);
        let r = r.unwrap_or_else(|fallo| Respuesta::Error { fallo, codigo: 0 });
        if enviar(&mut io::stdout(), &r).is_err() {
            break;
        }
    }
    Ok(())
}

fn responder(
    a: &mut Archivo,
    que: Que,
    o: &Orden,
    lienzo: &mut Lienzo,
) -> Result<Respuesta, Fallo> {
    match (que, o) {
        (Que::Video, Orden::Fotograma) => a.fotograma(lienzo),
        (Que::Sonido, Orden::Sonido) => a.sonido(lienzo),
        (Que::Video | Que::Sonido, Orden::Ir { ms }) => a.ir(*ms),
        (
            Que::Foto,
            Orden::Pagina {
                indice: 0,
                ancho,
                alto,
            },
        ) => a.foto(lienzo, *ancho, *alto),
        _ => Err(Fallo::OrdenInvalida),
    }
}

fn main() {
    // Un fallo inesperado cierra el visor sin dejar informes con el contenido.
    std::panic::set_hook(Box::new(|_| std::process::exit(3)));
    if let Err(fallo) = atender() {
        let _ = enviar(&mut io::stdout(), &Respuesta::Error { fallo, codigo: 0 });
    }
}
