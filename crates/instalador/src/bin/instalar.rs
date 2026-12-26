//! Instalador. `/silencio` instala sin preguntar y responde solo con el código de salida.
#![windows_subsystem = "windows"]
use instalador::windows::{avisar, error, preguntar};
use instalador::*;

mod paquete {
    include!(concat!(env!("OUT_DIR"), "/paquete.rs"));
}
use paquete::ARCHIVOS;

fn main() {
    let _ = aislamiento::protegerse();
    let silencio = std::env::args().skip(1).any(|a| a == "/silencio");
    let bytes: u64 = ARCHIVOS.iter().map(|a| a.1.len() as u64).sum();
    let hacer = || -> std::io::Result<Option<Sitios>> {
        let s = Sitios::del_usuario()?;
        if !silencio
            && !preguntar(&format!(
                "¿Instalar Descomprimidor {VERSION}?\n\n\
                 • Solo para tu usuario y sin permisos de administrador.\n\
                 • Ocupa {} MB, en {}\n\
                 • No cambia el programa con el que se abren tus comprimidos.\n\n\
                 Se quita desde Configuración > Aplicaciones.",
                bytes.div_ceil(1 << 20),
                s.carpeta.display()
            ))
        {
            return Ok(None);
        }
        copiar(&s, ARCHIVOS)?;
        anunciar(&s, bytes)?;
        Ok(Some(s))
    };
    match hacer() {
        Ok(Some(s)) if !silencio => {
            if preguntar("Instalado. Lo tienes en el menú Inicio.\n\n¿Abrirlo ahora?")
                && let Err(e) = std::process::Command::new(s.carpeta.join(PROGRAMA)).spawn()
            {
                avisar(&format!("No se ha podido abrir: {e}"));
            }
        }
        Ok(_) => {}
        Err(e) => {
            if !silencio {
                error(&format!("No se ha instalado.\n\n{e}"));
            }
            std::process::exit(1);
        }
    }
}
