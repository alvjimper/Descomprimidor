//! Desinstalador. `/silencio` no pregunta y conserva siempre la carpeta segura.
//! Un programa no puede borrarse a sí mismo mientras funciona, así que trabaja desde una copia
//! en la carpeta temporal, que Windows limpia cuando toca.
#![windows_subsystem = "windows"]
use instalador::windows::{avisar, error, preguntar, preguntar_con_cuidado};
use instalador::*;
use std::process::Command;

const COPIA: &str = "/copia";

fn mudarse(silencio: bool) -> std::io::Result<()> {
    let azar = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0u8);
    let carpeta = std::env::temp_dir().join(format!("descomprimidor-quitar-{azar:016x}"));
    std::fs::create_dir(&carpeta)?;
    let copia = carpeta.join("Desinstalar.exe");
    std::fs::copy(std::env::current_exe()?, &copia)?;
    let mut c = Command::new(copia);
    c.arg(COPIA).current_dir(&carpeta);
    if silencio {
        c.arg("/silencio");
    }
    c.spawn()?;
    Ok(())
}

fn quitar_todo(silencio: bool) -> std::io::Result<()> {
    let s = Sitios::del_usuario()?;
    if !silencio && !preguntar("¿Quitar Descomprimidor de este equipo?") {
        return Ok(());
    }
    quitar(&s)?;
    retirar(&s)?;
    if silencio {
        return Ok(());
    }
    let n = guardados(&s);
    if n > 0
        && !preguntar_con_cuidado(&format!(
            "En la carpeta segura quedan {n} archivos que sacaste de comprimidos.\n\n\
             ¿Borrarlos también? No se pueden recuperar. Si dices que no, seguirán ahí si vuelves \
             a instalar la app."
        ))
    {
        avisar("Descomprimidor se ha quitado. Tu carpeta segura sigue en su sitio.");
        return Ok(());
    }
    borrar_datos(&s)?;
    avisar("Descomprimidor se ha quitado.");
    Ok(())
}

fn main() {
    let _ = aislamiento::protegerse();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silencio = args.iter().any(|a| a == "/silencio");
    let r = if args.iter().any(|a| a == COPIA) {
        quitar_todo(silencio)
    } else {
        mudarse(silencio)
    };
    if let Err(e) = r {
        if !silencio {
            error(&format!("No se ha podido quitar del todo.\n\n{e}"));
        }
        std::process::exit(1);
    }
}
