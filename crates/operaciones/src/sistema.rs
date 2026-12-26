//! Funciones de Windows que la biblioteca estándar no ofrece.
use crate::{ErrorOp, Resultado};
use politica::Limites;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, HANDLE, SYSTEMTIME};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACL, ACL_REVISION, DACL_SECURITY_INFORMATION, GetTokenInformation, InitializeAcl,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SetFileSecurityW, TOKEN_QUERY,
    TOKEN_USER, TokenUser, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime,
};
use windows::core::{HSTRING, PWSTR};

/// `DRIVE_REMOTE`.
const DRIVE_REMOTA: u32 = 4;

/// Mueve dentro del mismo disco. Si el destino ya existe, falla: nunca reemplaza.
pub fn mover_sin_reemplazar(de: &Path, a: &Path) -> io::Result<()> {
    // SAFETY: ambas cadenas terminan en cero y viven durante la llamada.
    unsafe { MoveFileExW(&HSTRING::from(de), &HSTRING::from(a), MOVE_FILE_FLAGS(0)) }?;
    Ok(())
}

pub fn espacio_libre(carpeta: &Path) -> io::Result<u64> {
    let mut libre = 0u64;
    // SAFETY: cadena válida y puntero de salida válido.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(carpeta), Some(&mut libre), None, None) }?;
    Ok(libre)
}

/// Exige que la ruta esté entera en este equipo: ni en la red, ni en la nube sin descargar,
/// ni detrás de un enlace que lleve allí. Mira cada tramo antes de pasar al siguiente, sin
/// seguir ningún enlace, así que comprobarlo no conecta con nadie. Si no puede saberlo, la
/// rechaza. Quien ya controle este equipo podría cambiar un tramo después de mirarlo.
pub fn exigir_local(ruta: &Path) -> Resultado<()> {
    // Windows sigue como mucho 63 enlaces en una ruta.
    let mut saltos = 63;
    let mut pendiente = ruta.to_owned();
    'otra: loop {
        // Windows la entiende como `\\?\`, pero `absolute` la toma por una carpeta.
        let entera = match quitar_prefijo_nt(&pendiente) {
            Some(p) => p,
            None => std::path::absolute(&pendiente).map_err(|_| ErrorOp::EnLaRed)?,
        };
        let mut partes = entera.components();
        let Some(Component::Prefix(p)) = partes.next() else {
            return Err(ErrorOp::EnLaRed);
        };
        let resto: Vec<_> = partes.filter(|c| *c != Component::RootDir).collect();
        let mut sitio = match p.kind() {
            Prefix::Disk(l) | Prefix::VerbatimDisk(l) => {
                let letra = char::from(l);
                let raiz = HSTRING::from(format!("{letra}:\\"));
                // SAFETY: cadena válida, terminada en cero.
                if unsafe { GetDriveTypeW(&raiz) } == DRIVE_REMOTA {
                    return Err(ErrorOp::EnLaRed);
                }
                // Una letra puede ser otro nombre de una carpeta, también de red (`subst`).
                if let Some(d) = destino_de_letra(letra) {
                    if let Some(real) = quitar_prefijo_nt(Path::new(&d)) {
                        saltos = quedan(saltos)?;
                        pendiente = real.join(resto.iter().collect::<PathBuf>());
                        continue 'otra;
                    }
                    if !d.starts_with(r"\Device\") || d.starts_with(r"\Device\Mup") {
                        return Err(ErrorOp::EnLaRed);
                    }
                }
                PathBuf::from(format!("{letra}:\\"))
            }
            // Un disco de este equipo, nombrado por su número: Windows no los da a la red.
            Prefix::Verbatim(v) if es_volumen(v) => {
                PathBuf::from(format!(r"\\?\{}\", v.to_string_lossy()))
            }
            _ => return Err(ErrorOp::EnLaRed),
        };
        for (i, c) in resto.iter().enumerate() {
            let carpeta = sitio.clone();
            sitio.push(c);
            let m = match fs::symlink_metadata(&sitio) {
                Ok(m) => m,
                // Lo que no existe tampoco lleva a ninguna parte.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::NotADirectory
                            | io::ErrorKind::InvalidFilename
                    ) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(ErrorOp::Io("comprobar si está en este equipo", e)),
            };
            if m.file_attributes() & SIN_DESCARGAR != 0 {
                return Err(ErrorOp::SinDescargar);
            }
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && let Ok(d) = fs::read_link(&sitio)
            {
                saltos = quedan(saltos)?;
                pendiente = quitar_prefijo_nt(&d).unwrap_or_else(|| carpeta.join(d));
                pendiente.extend(&resto[i + 1..]);
                continue 'otra;
            }
        }
        return Ok(());
    }
}

/// Atributos de lo que está en la nube y se descargaría al abrirlo.
const SIN_DESCARGAR: u32 = FILE_ATTRIBUTE_OFFLINE.0
    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;

fn quedan(saltos: u32) -> Resultado<u32> {
    saltos.checked_sub(1).ok_or(ErrorOp::EnLaRed)
}

/// `\??\C:\x` es `C:\x`; con cualquier otra cosa detrás se conserva como `\\?\`.
fn quitar_prefijo_nt(p: &Path) -> Option<PathBuf> {
    let t = p.to_str()?.strip_prefix(r"\??\")?;
    let b = t.as_bytes();
    let letra = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    Some(match (letra, b.len()) {
        (true, 2) => format!("{t}\\").into(),
        (true, _) => t.into(),
        _ => format!(r"\\?\{t}").into(),
    })
}

fn es_volumen(v: &std::ffi::OsStr) -> bool {
    v.to_str().is_some_and(|v| {
        v.get(..7)
            .is_some_and(|i| i.eq_ignore_ascii_case("Volume{"))
            && v.ends_with('}')
    })
}

/// A qué apunta una letra de unidad. `None` si no existe.
fn destino_de_letra(letra: char) -> Option<String> {
    let mut b = [0u16; 1024];
    // SAFETY: cadena terminada en cero y búfer de salida con su tamaño real.
    let n = unsafe { QueryDosDeviceW(&HSTRING::from(format!("{letra}:")), Some(&mut b)) };
    let fin = b.iter().position(|c| *c == 0)?;
    (n != 0).then(|| String::from_utf16_lossy(&b[..fin]))
}

/// Que el buscador de Windows no lea ni copie en su índice lo que haya dentro.
pub fn no_indexar(carpeta: &Path) -> io::Result<()> {
    let a = fs::symlink_metadata(carpeta)?.file_attributes();
    let a = FILE_FLAGS_AND_ATTRIBUTES(a) | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    // SAFETY: cadena válida, terminada en cero.
    unsafe { SetFileAttributesW(&HSTRING::from(carpeta), a) }?;
    Ok(())
}

/// Archivo temporal que solo usa esta app y que Windows borra al cerrarlo, aunque la app
/// se cierre de golpe. Devuelve también cuánto puede ocupar: un tercio del sitio libre,
/// para que luego quepa lo extraído. `None` si no se puede: no es imprescindible.
pub fn archivo_pasajero(limites: &Limites) -> Option<(File, u64)> {
    let carpeta = std::env::temp_dir();
    exigir_local(&carpeta).ok()?;
    let max = espacio_libre(&carpeta)
        .ok()?
        .saturating_sub(limites.reserva)
        / 3;
    let azar = || RandomState::new().hash_one(std::process::id());
    let archivo = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        // Mientras haya memoria libre, Windows evita escribirlo en el disco.
        .attributes(FILE_ATTRIBUTE_TEMPORARY.0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(carpeta.join(format!("descomprimidor-{:016x}{:016x}.tmp", azar(), azar())))
        .ok()?;
    (max > 0).then_some((archivo, max))
}

/// Datos que confirman que es un archivo corriente.
pub fn es_archivo_normal(archivo: &File, bytes: u64) -> io::Result<bool> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: acceso vivo y estructura de salida del tipo esperado.
    unsafe { GetFileInformationByHandle(HANDLE(archivo.as_raw_handle()), &mut i) }?;
    let especial =
        FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_DEVICE.0;
    let largo = (u64::from(i.nFileSizeHigh) << 32) | u64::from(i.nFileSizeLow);
    Ok(i.dwFileAttributes & especial == 0 && i.nNumberOfLinks == 1 && largo == bytes)
}

/// Deja solo los permisos que se heredan de la carpeta donde está.
pub fn heredar_permisos(ruta: &Path) -> io::Result<()> {
    let mut vacia = ACL::default();
    // SAFETY: `vacia` tiene el tamaño declarado y vive durante la llamada. Una lista
    // vacía y no protegida hace que Windows aplique los permisos de la carpeta.
    unsafe {
        InitializeAcl(&mut vacia, size_of::<ACL>() as u32, ACL_REVISION)?;
        SetNamedSecurityInfoW(
            &HSTRING::from(ruta),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&vacia),
            None,
        )
        .ok()?;
    }
    Ok(())
}

/// Convierte segundos desde 1970 en una fecha. `local` indica hora sin zona, como
/// la que guarda ZIP. Las fechas absurdas se descartan.
pub fn fecha(segundos: i64, local: bool) -> Option<SystemTime> {
    const HASTA_1970: i64 = 11_644_473_600;
    let s = u64::try_from(segundos).ok().filter(|s| *s < 1 << 33)?;
    if !local {
        return Some(UNIX_EPOCH + Duration::from_secs(s));
    }
    let en_ft = |s: i64| {
        let t = (s + HASTA_1970) as u64 * 10_000_000;
        FILETIME {
            dwLowDateTime: t as u32,
            dwHighDateTime: (t >> 32) as u32,
        }
    };
    let (mut loc, mut utc, mut ft) = (
        SYSTEMTIME::default(),
        SYSTEMTIME::default(),
        FILETIME::default(),
    );
    // SAFETY: todas son estructuras válidas y propias.
    unsafe {
        FileTimeToSystemTime(&en_ft(segundos), &mut loc).ok()?;
        TzSpecificLocalTimeToSystemTime(None, &loc, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    let t = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    let s = (t / 10_000_000).checked_sub(HASTA_1970 as u64)?;
    Some(UNIX_EPOCH + Duration::from_secs(s))
}

/// Identificador de Windows del usuario actual, como texto.
fn usuario() -> io::Result<String> {
    let mut ficha = HANDLE::default();
    // `u64` da la alineación que necesita `TOKEN_USER`.
    let mut datos = [0u64; 32];
    let mut largo = 0u32;
    // SAFETY: punteros de salida válidos y con su tamaño real. Tras el éxito, `datos`
    // contiene un `TOKEN_USER` cuyo SID apunta dentro del propio búfer. La ficha y la
    // cadena se liberan una sola vez.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut ficha)?;
        let r = GetTokenInformation(
            ficha,
            TokenUser,
            Some(datos.as_mut_ptr().cast()),
            size_of_val(&datos) as u32,
            &mut largo,
        );
        let _ = windows::Win32::Foundation::CloseHandle(ficha);
        r?;
        let mut texto = PWSTR::null();
        ConvertSidToStringSidW((*datos.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut texto)?;
        let s = texto.to_string().map_err(io::Error::other);
        LocalFree(Some(HLOCAL(texto.0.cast())));
        s
    }
}

/// Solo entran el usuario y Windows, y nadie puede ejecutar lo que haya dentro.
/// 0x20 es el permiso de ejecutar; se deniega en los archivos, no en las carpetas,
/// donde ese mismo permiso significa «entrar».
pub fn proteger_sin_ejecucion(carpeta: &Path) -> io::Result<()> {
    let u = usuario()?;
    poner_reglas(
        carpeta,
        &format!("D:P(D;OIIO;0x20;;;WD)(A;OICI;FA;;;SY)(A;OICI;FA;;;{u})"),
    )
}

/// Carpeta del programa: el usuario y Windows la controlan, y los procesos aislados (AC y, en
/// modo estricto, S-1-15-2-2) solo pueden leerla, para poder arrancar.
pub fn permitir_lectura_aislada(carpeta: &Path) -> io::Result<()> {
    let u = usuario()?;
    poner_reglas(
        carpeta,
        &format!(
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{u})\
             (A;OICI;0x1200a9;;;AC)(A;OICI;0x1200a9;;;S-1-15-2-2)"
        ),
    )
}

fn poner_reglas(carpeta: &Path, reglas: &str) -> io::Result<()> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: cadenas válidas durante la llamada; el descriptor lo reserva Windows y
    // se libera una sola vez.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(reglas),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let r = SetFileSecurityW(
            &HSTRING::from(carpeta),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
        .ok();
        LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(r?)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn distingue_la_red() {
        for (r, red) in [
            (r"C:\a.zip", false),
            (r"a.zip", false),
            (r"\\?\C:\a.zip", false),
            (r"\??\C:\a.zip", false),
            (r"\\servidor\x\a.zip", true),
            ("//servidor/x/a.zip", true),
            (r"\\?\UNC\servidor\x\a.zip", true),
            (r"\\.\UNC\servidor\x\a.zip", true),
            (r"\\.\C:\a.zip", true),
            (r"\\.\pipe\x", true),
            (r"\\?\GLOBALROOT\Device\Mup\servidor\x\a.zip", true),
            (r"\??\UNC\servidor\x\a.zip", true),
            ("", true),
        ] {
            let r2 = exigir_local(Path::new(r));
            assert_eq!(matches!(r2, Err(ErrorOp::EnLaRed)), red, "{r}: {r2:?}");
            assert_eq!(r2.is_err(), red, "{r}: {r2:?}");
        }
    }

    #[test]
    fn sigue_los_enlaces_sin_conectar() {
        let base = std::env::temp_dir().join(format!("local-{}", std::process::id()));
        fs::create_dir_all(base.join("real")).unwrap();
        fs::write(base.join(r"real\a.zip"), b"x").unwrap();
        let mklink = |tipo: &str, nombre: &str, destino: &str| {
            std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", tipo])
                .arg(base.join(nombre))
                .arg(destino)
                .output()
                .is_ok_and(|s| s.status.success())
        };
        let real = base.join("real");
        assert!(mklink("/j", "bueno", real.to_str().unwrap()));
        assert!(exigir_local(&base.join(r"bueno\a.zip")).is_ok());
        assert!(mklink(
            "/j",
            "vueltas",
            base.join("vueltas").to_str().unwrap()
        ));
        assert!(exigir_local(&base.join(r"vueltas\a.zip")).is_err());
        // Crear enlaces simbólicos pide un permiso que no siempre se tiene.
        if mklink("/d", "malo", r"\\no-existe.invalid\x") {
            let antes = std::time::Instant::now();
            assert!(matches!(
                exigir_local(&base.join(r"malo\a.zip")),
                Err(ErrorOp::EnLaRed)
            ));
            assert!(
                antes.elapsed() < Duration::from_millis(500),
                "ha intentado conectar"
            );
        } else {
            eprintln!("sin permiso para crear enlaces simbólicos: no se prueba");
        }
        // Una letra de unidad que en realidad lleva a otro sitio, como hace `subst`.
        let letra = ('D'..='Z')
            .rev()
            .find(|l| destino_de_letra(*l).is_none())
            .unwrap();
        let unidad = HSTRING::from(format!("{letra}:"));
        let ruta = format!(r"{letra}:\a.zip");
        for (destino, bien) in [
            (format!(r"\??\{}", base.join("real").display()), true),
            (r"\??\UNC\no-existe.invalid\x".into(), false),
            (r"\Device\Mup\no-existe.invalid\x".into(), false),
        ] {
            let destino = HSTRING::from(destino);
            let quitar = DDD_RAW_TARGET_PATH | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE;
            // SAFETY: cadenas válidas; la letra estaba libre y se quita justo después.
            unsafe { DefineDosDeviceW(DDD_RAW_TARGET_PATH, &unidad, &destino) }.unwrap();
            let r = exigir_local(Path::new(&ruta));
            // SAFETY: igual que arriba.
            unsafe { DefineDosDeviceW(quitar, &unidad, &destino) }.unwrap();
            assert_eq!(r.is_ok(), bien, "{destino:?}: {r:?}");
        }
        // Así marca Windows lo que está en la nube sin descargar.
        let nube = base.join(r"real\a.zip");
        // SAFETY: cadena válida, terminada en cero.
        unsafe { SetFileAttributesW(&HSTRING::from(&*nube), FILE_ATTRIBUTE_OFFLINE) }.unwrap();
        assert!(matches!(exigir_local(&nube), Err(ErrorOp::SinDescargar)));
        fs::remove_dir_all(&base).unwrap();
    }
}
