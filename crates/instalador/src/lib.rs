//! Instala y desinstala para el usuario actual: sin administrador, sin Internet y sin tocar
//! nada fuera de sus carpetas y de su parte del registro.
pub mod windows;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROGRAMA: &str = "Descomprimidor.exe";
const FICHA: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Descomprimidor";
const ABRIR_CON: &str = r"Software\Classes\Applications\Descomprimidor.exe";
const TIPO: &str = "Descomprimidor.Comprimido";
const EXTENSIONES: &[&str] = &[
    ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".xz", ".txz", ".zst", ".001", ".01",
];

#[derive(Clone)]
pub struct Sitios {
    /// Aquí van los programas.
    pub carpeta: PathBuf,
    /// Aquí la app guarda la carpeta segura y sus ajustes.
    pub datos: PathBuf,
    /// Carpeta del menú Inicio.
    pub menu: PathBuf,
}

impl Sitios {
    pub fn del_usuario() -> io::Result<Self> {
        let variable = |n: &str| {
            std::env::var_os(n)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or_else(|| io::Error::other(format!("Windows no indica {n}")))
        };
        let (local, movil) = (variable("LOCALAPPDATA")?, variable("APPDATA")?);
        Ok(Self {
            carpeta: local.join(r"Programs\Descomprimidor"),
            datos: local.join("Descomprimidor"),
            menu: movil.join(r"Microsoft\Windows\Start Menu\Programs"),
        })
    }
    fn vecina(&self, final_: &str) -> PathBuf {
        self.carpeta
            .with_file_name(format!("Descomprimidor.{final_}"))
    }
    fn accesos(&self) -> [PathBuf; 2] {
        ["Descomprimidor.lnk", "Manual de Descomprimidor.lnk"].map(|n| self.menu.join(n))
    }
}

/// Borra una carpeta nuestra. Si en su sitio hay un enlace, quita el enlace y no lo que haya
/// al otro lado.
fn borrar(carpeta: &Path) -> io::Result<()> {
    match fs::symlink_metadata(carpeta) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_symlink() => fs::remove_dir(carpeta),
        Ok(_) => fs::remove_dir_all(carpeta),
    }
}

/// Mueve una carpeta. El antivirus puede retenerla un momento.
fn mover(de: &Path, a: &Path) -> io::Result<()> {
    let limite = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::rename(de, a) {
            Err(e) if Instant::now() < limite && matches!(e.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// Abre un ZIP inofensivo con lo recién copiado. Falla si en este equipo o en esta carpeta el
/// aislamiento no funciona: es mejor saberlo ahora.
fn funciona(carpeta: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const SIN_VENTANA: u32 = 0x0800_0000;
    let prueba = carpeta.join("prueba.zip");
    // Un ZIP vacío y correcto: basta para arrancar el extractor en su jaula.
    fs::write(&prueba, [b"PK\x05\x06".as_slice(), &[0; 18]].concat())?;
    let r = Command::new(carpeta.join("descomprimir.exe"))
        .arg("listar")
        .arg(&prueba)
        .stdin(Stdio::null())
        .creation_flags(SIN_VENTANA)
        .output();
    fs::remove_file(&prueba)?;
    let r = r?;
    if r.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "la prueba de aislamiento no ha funcionado: {}",
        String::from_utf8_lossy(&r.stderr).trim()
    )))
}

/// Deja la versión nueva en su sitio de un solo movimiento. Si algo falla, sigue la que hubiera.
pub fn copiar(s: &Sitios, archivos: &[(&str, &[u8])]) -> io::Result<()> {
    if !archivos.iter().any(|a| a.0 == PROGRAMA) {
        return Err(io::Error::other("el instalador está incompleto"));
    }
    let (nueva, vieja) = (s.vecina("nueva"), s.vecina("vieja"));
    // Restos de una instalación interrumpida: si falta la buena, se recupera la anterior.
    if vieja.exists() && !s.carpeta.exists() {
        mover(&vieja, &s.carpeta)?;
    }
    borrar(&nueva)?;
    borrar(&vieja)?;
    let preparar = || -> io::Result<()> {
        fs::create_dir_all(&nueva)?;
        operaciones::sistema::permitir_lectura_aislada(&nueva)?;
        for (nombre, datos) in archivos {
            fs::write(nueva.join(nombre), datos)?;
        }
        for (nombre, datos) in archivos {
            if fs::read(nueva.join(nombre))? != *datos {
                return Err(io::Error::other(format!("{nombre} no se ha copiado bien")));
            }
        }
        funciona(&nueva)
    };
    if let Err(e) = preparar() {
        let _ = borrar(&nueva);
        return Err(e);
    }
    let habia = s.carpeta.exists();
    if habia && let Err(e) = comprobar_cerrada(&s.carpeta).and_then(|()| mover(&s.carpeta, &vieja))
    {
        let _ = borrar(&nueva);
        return Err(en_uso(e));
    }
    if let Err(e) = mover(&nueva, &s.carpeta) {
        if habia {
            let _ = mover(&vieja, &s.carpeta);
        }
        let _ = borrar(&nueva);
        return Err(e);
    }
    let _ = borrar(&vieja);
    Ok(())
}

/// Windows deja mover una carpeta aunque sus programas estén en marcha, y quedarían mezcladas
/// dos versiones. En cambio, no deja abrir para escribir un programa en marcha.
fn comprobar_cerrada(carpeta: &Path) -> io::Result<()> {
    let limite = Instant::now() + Duration::from_secs(4);
    for e in fs::read_dir(carpeta)? {
        let ruta = e?.path();
        if ruta.extension().is_none_or(|x| x != "exe") {
            continue;
        }
        while let Err(e) = fs::OpenOptions::new().write(true).open(&ruta) {
            if Instant::now() > limite {
                return Err(en_uso(e));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

fn en_uso(e: io::Error) -> io::Error {
    if matches!(e.raw_os_error(), Some(5 | 32)) {
        io::Error::other("Descomprimidor está abierto. Ciérralo y repite.")
    } else {
        e
    }
}

/// Menú Inicio, lista de aplicaciones instaladas y «Abrir con». No cambia con qué programa se
/// abre nada: eso lo decide el usuario.
pub fn anunciar(s: &Sitios, bytes: u64) -> io::Result<()> {
    use windows::{acceso_directo, registrar, registrar_numero};
    let exe = s.carpeta.join(PROGRAMA);
    let quitar = s.carpeta.join("Desinstalar.exe");
    let texto = |p: &Path| p.to_string_lossy().into_owned();
    let entre = |p: &Path| format!("\"{}\"", p.display());
    fs::create_dir_all(&s.menu)?;
    let [app, manual] = s.accesos();
    acceso_directo(&app, &exe, "Abre y extrae comprimidos sin riesgo")?;
    acceso_directo(&manual, &s.carpeta.join("Manual.html"), "Manual breve")?;
    for (n, v) in [
        ("DisplayName", "Descomprimidor".to_owned()),
        ("DisplayVersion", VERSION.to_owned()),
        ("Publisher", "Descomprimidor".to_owned()),
        ("DisplayIcon", texto(&exe)),
        ("InstallLocation", texto(&s.carpeta)),
        ("UninstallString", entre(&quitar)),
        (
            "QuietUninstallString",
            format!("{} /silencio", entre(&quitar)),
        ),
    ] {
        registrar(FICHA, n, &v)?;
    }
    for (n, v) in [
        ("NoModify", 1),
        ("NoRepair", 1),
        ("EstimatedSize", (bytes >> 10) as u32),
    ] {
        registrar_numero(FICHA, n, v)?;
    }
    let orden = format!("{} \"%1\"", entre(&exe));
    registrar(ABRIR_CON, "FriendlyAppName", "Descomprimidor")?;
    registrar(&format!(r"{ABRIR_CON}\shell\open\command"), "", &orden)?;
    let tipo = format!(r"Software\Classes\{TIPO}");
    registrar(&tipo, "", "Archivo comprimido")?;
    registrar(&format!(r"{tipo}\shell\open\command"), "", &orden)?;
    registrar(
        &format!(r"{tipo}\DefaultIcon"),
        "",
        &format!("{},0", entre(&exe)),
    )?;
    for e in EXTENSIONES {
        registrar(&format!(r"{ABRIR_CON}\SupportedTypes"), e, "")?;
        registrar(&format!(r"Software\Classes\{e}\OpenWithProgids"), TIPO, "")?;
    }
    windows::refrescar();
    Ok(())
}

/// Lo contrario de `anunciar`. Sigue aunque falle una parte, y devuelve el primer fallo.
pub fn retirar(s: &Sitios) -> io::Result<()> {
    use windows::{olvidar, olvidar_valor};
    let mut r = Ok(());
    let mut hacer = |x: io::Result<()>| {
        if r.is_ok() {
            r = x;
        }
    };
    for a in s.accesos() {
        hacer(match fs::remove_file(a) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        });
    }
    for e in EXTENSIONES {
        hacer(olvidar_valor(
            &format!(r"Software\Classes\{e}\OpenWithProgids"),
            TIPO,
        ));
    }
    hacer(olvidar(&format!(r"Software\Classes\{TIPO}")));
    hacer(olvidar(ABRIR_CON));
    hacer(olvidar(FICHA));
    windows::refrescar();
    r
}

/// Quita los programas. Primero aparta la carpeta entera: si la app está abierta, no se rompe
/// a medias.
pub fn quitar(s: &Sitios) -> io::Result<()> {
    if !s.carpeta.exists() {
        return Ok(());
    }
    comprobar_cerrada(&s.carpeta)?;
    let vieja = s.vecina("vieja");
    borrar(&vieja)?;
    mover(&s.carpeta, &vieja).map_err(en_uso)?;
    borrar(&vieja)
}

/// Archivos que quedan en la carpeta segura.
pub fn guardados(s: &Sitios) -> usize {
    fs::read_dir(s.datos.join("segura")).map_or(0, |d| {
        d.flatten()
            .filter(|e| e.file_name().len() == 32 && e.file_type().is_ok_and(|t| t.is_file()))
            .count()
    })
}
pub fn borrar_datos(s: &Sitios) -> io::Result<()> {
    borrar(&s.datos)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn sitios(n: &str) -> Sitios {
        let r = std::env::temp_dir().join(format!("instalador-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&r);
        fs::create_dir_all(r.join("carpeta")).unwrap();
        Sitios {
            carpeta: r.join("carpeta"),
            datos: r.join("datos"),
            menu: r.join("menu"),
        }
    }
    fn raiz(s: &Sitios) -> &Path {
        s.carpeta.parent().unwrap()
    }

    #[test]
    fn si_falla_sigue_la_version_anterior() {
        let s = sitios("falla");
        fs::write(s.carpeta.join(PROGRAMA), "la de antes").unwrap();
        // Ni vacío, ni sin la app, ni con programas que no funcionan.
        let rotos: [&[(&str, &[u8])]; 3] = [
            &[],
            &[("otro.exe", b"x")],
            &[
                (PROGRAMA, b"nueva"),
                ("descomprimir.exe", b"no es un programa"),
            ],
        ];
        for archivos in rotos {
            assert!(copiar(&s, archivos).is_err());
            assert_eq!(fs::read(s.carpeta.join(PROGRAMA)).unwrap(), b"la de antes");
            assert_eq!(fs::read_dir(raiz(&s)).unwrap().count(), 1);
        }
        fs::remove_dir_all(raiz(&s)).unwrap();
    }

    #[test]
    fn no_quita_nada_si_la_app_esta_abierta() {
        let s = sitios("abierta");
        let app = s.carpeta.join(PROGRAMA);
        fs::write(&app, "x").unwrap();
        let uso = fs::File::open(&app).unwrap();
        assert!(quitar(&s).is_err());
        assert!(app.exists());
        drop(uso);
        // Un programa de verdad en marcha.
        fs::copy(r"C:\Windows\System32\more.com", &app).unwrap();
        let mut c = Command::new(&app).stdin(Stdio::piped()).spawn().unwrap();
        assert!(quitar(&s).is_err());
        assert!(app.exists());
        c.kill().unwrap();
        c.wait().unwrap();
        quitar(&s).unwrap();
        assert_eq!(fs::read_dir(raiz(&s)).unwrap().count(), 0);
        fs::remove_dir_all(raiz(&s)).unwrap();
    }

    #[test]
    fn no_atraviesa_enlaces_al_borrar() {
        let s = sitios("enlace");
        let ajena = raiz(&s).join("ajena");
        fs::create_dir(&ajena).unwrap();
        fs::write(ajena.join("importante"), "x").unwrap();
        let r = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&s.datos, &ajena])
            .output()
            .unwrap();
        assert!(r.status.success());
        borrar_datos(&s).unwrap();
        assert!(!s.datos.exists() && ajena.join("importante").exists());
        fs::remove_dir_all(raiz(&s)).unwrap();
    }
}
