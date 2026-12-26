//! Visor de vídeo y sonido. Vive dentro de la jaula y atiende un solo archivo, que recibe
//! como acceso de lectura ya abierto. Dibuja en memoria compartida.
#![windows_subsystem = "windows"]

mod accesos;
mod audio;
mod color;
mod flujo;
mod video;

use protocolo::{Fallo, Motor, Orden, Respuesta, enviar, recibir};
use std::io::{self, Stdin, Stdout};

/// Conversación con el proceso principal.
struct Canal {
    entrada: Stdin,
    salida: Stdout,
}
impl Canal {
    fn orden(&mut self) -> io::Result<Orden> {
        recibir(&mut self.entrada)
    }
    fn responder(&mut self, r: &Respuesta) -> io::Result<()> {
        enviar(&mut self.salida, r)
    }
}

/// Error con el código de Windows, si lo hay, para poder diagnosticarlo.
type Resultado<T> = Result<T, (Fallo, i32)>;

fn atender(canal: &mut Canal) -> Resultado<()> {
    const TUBERIA: (Fallo, i32) = (Fallo::OrdenInvalida, 0);
    let Ok(Orden::Abrir {
        motor,
        archivo,
        memoria,
        capacidad,
        ..
    }) = canal.orden()
    else {
        return Err(TUBERIA);
    };
    let (archivo, mut lienzo) =
        accesos::recibir(archivo, memoria, capacidad).ok_or((Fallo::OrdenInvalida, 0))?;
    match motor {
        Motor::Video => video::atender(canal, archivo, &mut lienzo),
        // Los atiende `visor-simple`, con una jaula más estricta.
        Motor::Pdf | Motor::Imagen | Motor::Texto => Err(TUBERIA),
    }
}

fn main() {
    // Un fallo inesperado cierra el visor sin dejar informes con el contenido.
    std::panic::set_hook(Box::new(|_| std::process::exit(3)));
    let mut canal = Canal {
        entrada: io::stdin(),
        salida: io::stdout(),
    };
    if let Err((fallo, codigo)) = atender(&mut canal) {
        let _ = canal.responder(&Respuesta::Error { fallo, codigo });
    }
}
