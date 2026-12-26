//! Versión de consola, para probar el extractor hasta que exista la ventana.
use operaciones::{
    Apertura, Comprimido, Conflicto, ErrorOp, Opciones, Progreso, Secreto, ruta_visible,
};
use politica::visible;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleMode,
};
use windows::core::BOOL;
use zeroize::Zeroizing;

static CANCELAR: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn al_interrumpir(_: u32) -> BOOL {
    CANCELAR.store(true, Ordering::Relaxed);
    true.into()
}

const USO: &str = "Uso:
  descomprimir listar <archivo>
  descomprimir extraer <archivo> <carpeta> [--omitir | --renombrar | --reemplazar] [--acepto-riesgos]

Si hace falta contraseña, se pide sin mostrarla. No se admite como argumento, porque
quedaría en el historial de la consola.

Si el archivo está en otro equipo, hay que añadir --acepto-red: al abrirlo, Windows puede
identificarse allí con tu cuenta.

Ctrl+C cancela y borra lo que estuviera a medias.";

/// Pide la contraseña sin enseñarla mientras se escribe.
fn pedir_clave() -> Option<Secreto> {
    eprint!("Contraseña: ");
    let mut texto = Zeroizing::new(String::with_capacity(Secreto::LARGO_MAX + 2));
    let mut modo = CONSOLE_MODE::default();
    let consola = std::io::stdin().is_terminal();
    // SAFETY: el acceso a la entrada es del propio proceso y `modo` es una variable propia.
    let entrada = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok()?;
    if consola {
        // SAFETY: como arriba. Si no se puede ocultar, no se pide.
        unsafe {
            GetConsoleMode(entrada, &mut modo).ok()?;
            SetConsoleMode(entrada, modo & !ENABLE_ECHO_INPUT).ok()?;
        }
    }
    let leido = std::io::stdin().read_line(&mut texto);
    if consola {
        // SAFETY: se restaura el modo que había.
        let _ = unsafe { SetConsoleMode(entrada, modo) };
    }
    eprintln!();
    leido.ok()?;
    let limpio = texto.trim_end_matches(['\r', '\n']).len();
    texto.truncate(limpio);
    Secreto::nuevo(texto)
}

/// Abre el comprimido, pidiendo la contraseña si ni siquiera se ve la lista sin ella.
fn abrir(ruta: &str) -> Result<Comprimido, String> {
    let mut clave = None;
    for _ in 0..4 {
        let ap = Apertura {
            clave: clave.take(),
            cancelar: Some(&CANCELAR),
            ..Default::default()
        };
        match Comprimido::abrir(Path::new(ruta), ap) {
            Err(e @ (ErrorOp::NecesitaClave | ErrorOp::ClaveIncorrecta)) => {
                eprintln!("{e}");
                clave = Some(pedir_clave().ok_or("No se ha escrito ninguna contraseña.")?);
            }
            r => return r.map_err(|e| e.to_string()),
        }
    }
    Err("Demasiados intentos.".into())
}

fn mostrar(c: &Comprimido, indices: impl Iterator<Item = usize>) {
    for i in indices {
        let e = &c.elementos[i];
        let estado = match &e.ruta {
            Err(m) => format!("BLOQUEADO: {m}"),
            Ok(_) if e.avisos.is_empty() && e.cifrado => "permitido, con contraseña".into(),
            Ok(_) if e.avisos.is_empty() => "permitido".into(),
            Ok(_) => {
                let v: Vec<_> = e.avisos.iter().map(ToString::to_string).collect();
                format!("AVISO: {}", v.join("; "))
            }
        };
        println!(
            "{:>14}  {}  [{estado}]",
            match e.bytes {
                _ if e.carpeta => "carpeta".into(),
                Some(b) => b.to_string(),
                None => "?".into(),
            },
            visible(&e.nombre)
        );
    }
}

fn ejecutar(args: &[&str]) -> Result<(), String> {
    match args {
        ["listar", archivo] => {
            let c = abrir(archivo)?;
            mostrar(&c, 0..c.elementos.len());
            Ok(())
        }
        ["extraer", archivo, carpeta, resto @ ..] => {
            let mut conflicto = Conflicto::Preguntar;
            let mut aceptar_avisos = false;
            for r in resto {
                match *r {
                    "--omitir" => conflicto = Conflicto::Omitir,
                    "--renombrar" => conflicto = Conflicto::Renombrar,
                    "--reemplazar" => conflicto = Conflicto::Reemplazar,
                    "--acepto-riesgos" => aceptar_avisos = true,
                    _ => return Err(USO.into()),
                }
            }
            let mut c = abrir(archivo)?;
            let mut pintar = |p: Progreso| {
                let falta = p
                    .restante()
                    .map_or("?".into(), |d| format!("{} s", d.as_secs()));
                eprint!(
                    "\r{} de {} archivos, {:.0} MB/s, faltan {falta}      ",
                    p.archivos,
                    p.de,
                    p.por_segundo() / 1e6
                );
                let _ = std::io::stderr().flush();
            };
            let mut intentos = 3;
            let r = loop {
                let op = Opciones {
                    conflicto,
                    aceptar_avisos,
                    cancelar: Some(&CANCELAR),
                    progreso: Some(&mut pintar),
                    ..Default::default()
                };
                match c.extraer(Path::new(carpeta), op) {
                    Err(e @ (ErrorOp::NecesitaClave | ErrorOp::ClaveIncorrecta))
                        if intentos > 0 =>
                    {
                        intentos -= 1;
                        eprintln!("\n{e}");
                        c.poner_clave(pedir_clave().ok_or("No se ha escrito ninguna contraseña.")?);
                    }
                    r => break r,
                }
            };
            match r {
                Ok(i) => {
                    println!(
                        "\r{} archivos, {:.1} MB en {:.2} s                    ",
                        i.archivos,
                        i.bytes as f64 / 1e6,
                        i.tiempo.as_secs_f64()
                    );
                    mostrar(&c, i.bloqueados.iter().map(|b| b.0));
                    for (n, f) in i.danados {
                        println!("NO EXTRAÍDO: {} ({f:?})", visible(&c.elementos[n].nombre));
                    }
                    if !i.omitidos.is_empty() {
                        println!("{} archivos omitidos porque ya existían", i.omitidos.len());
                    }
                    if i.sin_marca {
                        println!(
                            "Aviso: este disco no conserva la marca «descargado de Internet»."
                        );
                    }
                    Ok(())
                }
                Err(ErrorOp::NecesitaConfirmacion(v)) => {
                    mostrar(&c, v.iter().copied());
                    Err("No se ha extraído nada. Si confías en estos archivos, repite con --acepto-riesgos.".into())
                }
                Err(ErrorOp::YaExisten(v)) => {
                    v.iter()
                        .take(20)
                        .for_each(|p| println!("ya existe: {}", ruta_visible(p)));
                    Err(
                        "No se ha extraído nada. Elige --omitir, --renombrar o --reemplazar."
                            .into(),
                    )
                }
                Err(e) => Err(format!("No se ha extraído nada: {e}")),
            }
        }
        _ => Err(USO.into()),
    }
}

fn main() {
    let _ = aislamiento::protegerse();
    // SAFETY: el manejador es una función estática que solo cambia un indicador.
    let _ = unsafe { SetConsoleCtrlHandler(Some(al_interrumpir), true) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(e) = ejecutar(&args) {
        eprintln!("\n{e}");
        std::process::exit(1);
    }
}
