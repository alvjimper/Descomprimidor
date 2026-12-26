use crate::{MemoriaCompartida, mitigacion::*};
use std::ffi::c_void;
use std::fs::File;
use std::mem::{size_of, size_of_val};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_WRITE_DATA, SYNCHRONIZE};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Memory::FILE_MAP_WRITE;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::{
    PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT, PROCESS_CREATION_CHILD_PROCESS_RESTRICTED,
};
use windows::core::{BOOL, Error, HSTRING, PCWSTR, PWSTR};

/// Mitigaciones que se exigen a todos los procesos aislados.
pub const MITIGACIONES: u64 = DEP
    | REUBICAR_IMAGENES
    | CERRAR_SI_MONTON_CORRUPTO
    | ASLR_ASCENDENTE
    | ASLR_ALTA_ENTROPIA
    | COMPROBAR_ACCESOS
    | SIN_PUNTOS_DE_EXTENSION
    | SIN_CODIGO_DINAMICO
    | SOLO_SALTOS_VALIDOS
    | SIN_FUENTES_AJENAS
    | SIN_DLL_REMOTAS
    | SIN_DLL_POCO_FIABLES
    | PREFERIR_SYSTEM32;

/// Segundo grupo: continuidad del cargador (1 << 4), protección frente a
/// manipulación de módulos (1 << 12), mitigaciones de ejecución especulativa y pila
/// protegida por el procesador (1 << 28), que Windows ignora si el procesador no la tiene.
pub const MITIGACIONES_2: u64 = (1 << 4) | (1 << 12) | (1 << 16) | (1 << 24) | (1 << 28);

#[derive(Debug)]
pub enum ErrorJaula {
    /// Windows rechazó un paso de la preparación.
    Preparar(&'static str, Error),
    /// El proceso se creó, pero la comprobación no encontró la protección.
    Comprobar(&'static str),
    Argumento,
}

impl std::fmt::Display for ErrorJaula {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preparar(paso, e) => write!(f, "no se pudo preparar «{paso}»: {e}"),
            Self::Comprobar(que) => write!(f, "la protección «{que}» no está activa"),
            Self::Argumento => write!(f, "argumento no válido"),
        }
    }
}
impl std::error::Error for ErrorJaula {}

trait Paso<T> {
    fn paso(self, nombre: &'static str) -> Result<T, ErrorJaula>;
}
impl<T> Paso<T> for windows::core::Result<T> {
    fn paso(self, nombre: &'static str) -> Result<T, ErrorJaula> {
        self.map_err(|e| ErrorJaula::Preparar(nombre, e))
    }
}

#[cfg(feature = "fallos-de-prueba")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalloProvocado {
    SinAppContainer,
    SinJob,
    SinBloqueoDeHijos,
    SinMitigaciones,
    IdentidadInvalida,
    SinLpac,
    SinBloqueoGrafico,
}

pub struct Config<'a> {
    pub programa: &'a Path,
    pub argumentos: &'a [&'a str],
    pub memoria_max: usize,
    /// Permisos de Windows con nombre. Ninguno puede ser de red. El modo LPAC, sin los
    /// permisos comunes a todas las apps aisladas, no es opcional: en el corriente Windows
    /// acepta abrir el navegador por encargo.
    pub permisos: &'a [&'a str],
    /// Mitigaciones añadidas a las obligatorias.
    pub extra: u64,
    #[cfg(feature = "fallos-de-prueba")]
    pub fallo: Option<FalloProvocado>,
}

impl<'a> Config<'a> {
    pub fn nueva(programa: &'a Path, argumentos: &'a [&'a str]) -> Self {
        Self {
            programa,
            argumentos,
            memoria_max: 1 << 30,
            permisos: &[],
            extra: 0,
            #[cfg(feature = "fallos-de-prueba")]
            fallo: None,
        }
    }
}

/// Lo mínimo para que Windows descodifique y suene en LPAC: sin cualquiera de los cinco deja de
/// funcionar algo (los dos últimos, HEVC, VP9 y AV1, que vienen en paquetes de la Tienda). No dan acceso a la red ni a archivos del usuario.
pub const PERMISOS_DE_MEDIOS: &[&str] = &[
    "registryRead",
    "lpacCom",
    "lpacMedia",
    "lpacAppExperience",
    "lpacIdentityServices",
];

/// Proceso aislado en marcha. Al soltarlo, Windows lo termina.
pub struct Jaula {
    proceso: OwnedHandle,
    _job: OwnedHandle,
    pub entrada: Option<File>,
    pub salida: Option<File>,
}

struct Sid(PSID);
impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: el SID lo reservó Windows para nosotros y se libera una vez.
        unsafe { FreeSid(self.0) };
    }
}

fn h(o: &OwnedHandle) -> HANDLE {
    HANDLE(o.as_raw_handle())
}

/// Registro temporal que Windows exige para crear un AppContainer. Al soltarlo se
/// borra, incluida la carpeta privada que Windows le asigna.
struct Perfil {
    nombre: HSTRING,
    sid: Sid,
}
impl Perfil {
    /// Identidad nueva y aleatoria por proceso: dos visores no pueden tocarse entre sí.
    fn nuevo() -> Result<Self, ErrorJaula> {
        let mut azar = [0u8; 16];
        // SAFETY: `azar` es un búfer válido; se usa el generador del sistema.
        unsafe { BCryptGenRandom(None, &mut azar, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
            .ok()
            .paso("identidad aleatoria")?;
        let azar: String = azar.iter().map(|b| format!("{b:02x}")).collect();
        let nombre = HSTRING::from(format!("Descompresor.{azar}"));
        // SAFETY: las cadenas viven durante la llamada; el SID pasa a `Sid`.
        let sid = unsafe { CreateAppContainerProfile(&nombre, &nombre, &nombre, None) }
            .map(Sid)
            .paso("identidad AppContainer")?;
        Ok(Self { nombre, sid })
    }
    fn borrar(&mut self) -> Result<(), ErrorJaula> {
        if self.nombre.is_empty() {
            return Ok(());
        }
        // SAFETY: borra únicamente el perfil aleatorio que creó `nuevo`.
        let r = unsafe { DeleteAppContainerProfile(&self.nombre) };
        self.nombre = HSTRING::new();
        r.paso("retirar el perfil temporal")
    }
}
impl Drop for Perfil {
    fn drop(&mut self) {
        let _ = self.borrar();
    }
}

/// `SE_GROUP_ENABLED`.
const ACTIVADO: u32 = 4;

/// Identificadores de Windows de unos permisos con nombre.
struct Permisos {
    /// Lo que reservó Windows: hay que liberarlo.
    reservado: Vec<*mut c_void>,
    lista: Vec<SID_AND_ATTRIBUTES>,
}
impl Permisos {
    fn nuevos(nombres: &[&str]) -> Result<Self, ErrorJaula> {
        let mut s = Self {
            reservado: Vec::new(),
            lista: Vec::new(),
        };
        for n in nombres {
            // Lista de permitidos: ni por descuido se puede pedir uno de red.
            if !PERMISOS_DE_MEDIOS.contains(n) {
                return Err(ErrorJaula::Argumento);
            }
            let (mut grupos, mut sids) = (std::ptr::null_mut(), std::ptr::null_mut());
            let (mut n_grupos, mut n_sids) = (0, 0);
            // SAFETY: punteros de salida válidos. Windows devuelve dos listas con las
            // longitudes indicadas; se apunta todo para liberarlo al soltar `s`, y los SID
            // siguen vivos hasta entonces.
            unsafe {
                DeriveCapabilitySidsFromName(
                    &HSTRING::from(*n),
                    &mut grupos,
                    &mut n_grupos,
                    &mut sids,
                    &mut n_sids,
                )
                .paso("permisos con nombre")?;
                for i in 0..n_grupos as usize {
                    s.reservado.push((*grupos.add(i)).0);
                }
                for i in 0..n_sids as usize {
                    s.reservado.push((*sids.add(i)).0);
                    s.lista.push(SID_AND_ATTRIBUTES {
                        Sid: *sids.add(i),
                        Attributes: ACTIVADO,
                    });
                }
                s.reservado.extend([grupos.cast(), sids.cast()]);
            }
        }
        Ok(s)
    }
}
impl Drop for Permisos {
    fn drop(&mut self) {
        for p in &self.reservado {
            // SAFETY: lo reservó Windows con LocalAlloc y se libera una sola vez.
            unsafe { LocalFree(Some(HLOCAL(*p))) };
        }
    }
}

fn crear_job(memoria_max: usize) -> Result<OwnedHandle, ErrorJaula> {
    // SAFETY: job nuevo y sin nombre; el resultado pasa a un propietario único.
    let job = unsafe {
        OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null()).paso("Job Object")?.0)
    };
    let mut limites = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limites.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limites.BasicLimitInformation.ActiveProcessLimit = 1;
    limites.ProcessMemoryLimit = memoria_max;
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_EXITWINDOWS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    };
    // SAFETY: cada puntero apunta a la estructura que corresponde a su clase, con su
    // tamaño exacto, y ambas viven durante la llamada.
    unsafe {
        SetInformationJobObject(
            h(&job),
            JobObjectExtendedLimitInformation,
            (&raw const limites).cast(),
            size_of_val(&limites) as u32,
        )
        .paso("límites del Job Object")?;
        SetInformationJobObject(
            h(&job),
            JobObjectBasicUIRestrictions,
            (&raw const ui).cast(),
            size_of_val(&ui) as u32,
        )
        .paso("límites de interfaz")?;
    }
    Ok(job)
}

/// Devuelve (lectura, escritura). Ninguno se hereda por defecto.
fn tuberia() -> Result<(OwnedHandle, OwnedHandle), ErrorJaula> {
    let (mut lee, mut escribe) = (HANDLE::default(), HANDLE::default());
    // SAFETY: los dos punteros son válidos; si tiene éxito, ambos accesos son nuestros.
    unsafe {
        CreatePipe(&mut lee, &mut escribe, None, 64 << 10).paso("canal de mensajes")?;
        Ok((
            OwnedHandle::from_raw_handle(lee.0),
            OwnedHandle::from_raw_handle(escribe.0),
        ))
    }
}

/// Lista de atributos de arranque. Los valores deben vivir más que la lista,
/// por eso `poner` pide referencias con la misma vida.
struct Atributos<'a> {
    // `usize` garantiza la alineación que espera Windows.
    datos: Vec<usize>,
    _vida: std::marker::PhantomData<&'a ()>,
}
impl<'a> Atributos<'a> {
    fn nuevos(cantidad: u32) -> Result<Self, ErrorJaula> {
        let mut bytes = 0usize;
        // SAFETY: la primera llamada solo pregunta el tamaño; la segunda recibe un
        // búfer de al menos ese tamaño.
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, cantidad, None, &mut bytes);
            let mut datos = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            InitializeProcThreadAttributeList(
                Some(LPPROC_THREAD_ATTRIBUTE_LIST(datos.as_mut_ptr().cast())),
                cantidad,
                None,
                &mut bytes,
            )
            .paso("atributos de arranque")?;
            Ok(Self {
                datos,
                _vida: std::marker::PhantomData,
            })
        }
    }
    fn lista(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.datos.as_mut_ptr().cast())
    }
    fn poner<T: ?Sized>(
        &mut self,
        cual: u32,
        valor: &'a T,
        nombre: &'static str,
    ) -> Result<(), ErrorJaula> {
        // SAFETY: la lista está inicializada; `valor` vive al menos `'a`, igual que ella.
        unsafe {
            UpdateProcThreadAttribute(
                self.lista(),
                0,
                cual as usize,
                Some(std::ptr::from_ref(valor).cast::<c_void>()),
                size_of_val(valor),
                None,
                None,
            )
        }
        .paso(nombre)
    }
}
impl Drop for Atributos<'_> {
    fn drop(&mut self) {
        // SAFETY: la lista se inicializó en `nuevos` y se destruye una vez.
        unsafe { DeleteProcThreadAttributeList(self.lista()) };
    }
}

fn linea_de_ordenes(cfg: &Config) -> Result<Vec<u16>, ErrorJaula> {
    let mut linea = vec![u16::from(b'"')];
    linea.extend(cfg.programa.as_os_str().encode_wide());
    linea.push(u16::from(b'"'));
    for a in cfg.argumentos {
        // Los argumentos los pone siempre el principal; estos caracteres nunca hacen falta.
        if a.contains(['"', '\0']) || a.ends_with('\\') {
            return Err(ErrorJaula::Argumento);
        }
        linea.extend(format!(" \"{a}\"").encode_utf16());
    }
    linea.push(0);
    Ok(linea)
}

/// Entorno mínimo: el proceso no recibe el nombre del usuario, sus rutas ni secretos.
fn entorno() -> Vec<u16> {
    let raiz = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let unidad = raiz.get(..2).unwrap_or("C:");
    // Windows exige LOCALAPPDATA y la sustituye por la carpeta del perfil temporal.
    format!("LOCALAPPDATA={raiz}\\System32\0PATH={raiz}\\System32\0SystemDrive={unidad}\0SystemRoot={raiz}\0windir={raiz}\0\0")
        .encode_utf16()
        .collect()
}

pub fn lanzar(cfg: &Config) -> Result<Jaula, ErrorJaula> {
    #[cfg(feature = "fallos-de-prueba")]
    let fallo = cfg.fallo;
    #[cfg(feature = "fallos-de-prueba")]
    let provocar = |f| fallo == Some(f);
    #[cfg(feature = "fallos-de-prueba")]
    use FalloProvocado as F;

    let mut perfil = Perfil::nuevo()?;
    let job = crear_job(cfg.memoria_max)?;
    let (hijo_lee, entrada) = tuberia()?;
    let (salida, hijo_escribe) = tuberia()?;
    for extremo in [&hijo_lee, &hijo_escribe] {
        // SAFETY: el acceso está vivo; solo se marca como heredable.
        unsafe { SetHandleInformation(h(extremo), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .paso("canal de mensajes")?;
    }

    // Ni red, ni bibliotecas del usuario, ni dispositivos: solo lo que diga `permisos`.
    let mut permisos = Permisos::nuevos(cfg.permisos)?;
    #[allow(unused_mut)]
    let mut capacidades = SECURITY_CAPABILITIES {
        AppContainerSid: perfil.sid.0,
        // Sin permisos, Windows exige que no haya ni lista.
        Capabilities: if permisos.lista.is_empty() {
            std::ptr::null_mut()
        } else {
            permisos.lista.as_mut_ptr()
        },
        CapabilityCount: permisos.lista.len() as u32,
        ..Default::default()
    };
    #[cfg(feature = "fallos-de-prueba")]
    if provocar(F::IdentidadInvalida) {
        capacidades.AppContainerSid = PSID::default();
    }
    let heredables = [h(&hijo_lee), h(&hijo_escribe)];
    #[allow(unused_mut)]
    let mut mitigaciones = [MITIGACIONES | cfg.extra, MITIGACIONES_2];
    #[cfg(feature = "fallos-de-prueba")]
    if provocar(F::SinBloqueoGrafico) {
        mitigaciones[0] &= !SIN_WIN32K;
    }
    let sin_hijos = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    let sin_paquetes = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    let jobs = [h(&job)];

    let mut atributos = Atributos::nuevos(6)?;
    #[cfg(feature = "fallos-de-prueba")]
    let (con_ac, con_job, con_hijos, con_mit, con_lpac) = (
        !provocar(F::SinAppContainer),
        !provocar(F::SinJob),
        !provocar(F::SinBloqueoDeHijos),
        !provocar(F::SinMitigaciones),
        !provocar(F::SinLpac),
    );
    #[cfg(not(feature = "fallos-de-prueba"))]
    let (con_ac, con_job, con_hijos, con_mit, con_lpac) = (true, true, true, true, true);

    atributos.poner(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        &heredables,
        "accesos heredados",
    )?;
    if con_ac {
        atributos.poner(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            &capacidades,
            "AppContainer",
        )?;
    }
    if con_job {
        atributos.poner(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs, "Job Object")?;
    }
    if con_hijos {
        atributos.poner(
            PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
            &sin_hijos,
            "sin procesos hijos",
        )?;
    }
    if con_mit {
        atributos.poner(
            PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
            &mitigaciones,
            "mitigaciones",
        )?;
    }
    if con_lpac {
        atributos.poner(
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            &sin_paquetes,
            "modo LPAC",
        )?;
    }

    let mut linea = linea_de_ordenes(cfg)?;
    let programa = HSTRING::from(cfg.programa);
    let entorno = entorno();
    let mut carpeta = [0u16; 260];
    // SAFETY: búfer válido; el último elemento queda siempre a cero.
    unsafe { GetSystemDirectoryW(Some(&mut carpeta[..259])) };
    let inicio = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: heredables[0],
            hStdOutput: heredables[1],
            ..Default::default()
        },
        lpAttributeList: atributos.lista(),
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: todas las cadenas terminan en cero y viven durante la llamada; `inicio`
    // declara su tamaño ampliado y la lista de atributos sigue viva.
    unsafe {
        CreateProcessW(
            &programa,
            Some(PWSTR(linea.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_SUSPENDED
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | DETACHED_PROCESS,
            Some(entorno.as_ptr().cast()),
            PCWSTR(carpeta.as_ptr()),
            (&raw const inicio).cast(),
            &mut info,
        )
    }
    .paso("crear el proceso aislado")?;
    // SAFETY: tras el éxito, los dos accesos son nuestros y se cerrarán una vez.
    let (proceso, hilo) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess.0),
            OwnedHandle::from_raw_handle(info.hThread.0),
        )
    };
    let jaula = Jaula {
        proceso,
        _job: job,
        entrada: Some(File::from(entrada)),
        salida: Some(File::from(salida)),
    };

    // El proceso existe pero todavía no ha ejecutado ni una instrucción.
    // Al retirar ya el perfil, se queda también sin carpeta privada donde escribir.
    if let Err(e) = jaula
        .comprobar(&perfil.sid, &permisos, cfg)
        .and_then(|()| perfil.borrar())
    {
        jaula.terminar();
        return Err(e);
    }
    // SAFETY: es el hilo principal, suspendido, del proceso recién creado.
    if unsafe { ResumeThread(h(&hilo)) } == u32::MAX {
        let e = Error::from_thread();
        jaula.terminar();
        return Err(ErrorJaula::Preparar("arrancar", e));
    }
    Ok(jaula)
}

impl Jaula {
    /// Pregunta a Windows, no a nuestra configuración, si cada protección está activa.
    fn comprobar(&self, sid: &Sid, permisos: &Permisos, cfg: &Config) -> Result<(), ErrorJaula> {
        let proceso = h(&self.proceso);
        let mut token = HANDLE::default();
        // SAFETY: proceso vivo y puntero de salida válido.
        unsafe { OpenProcessToken(proceso, TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) }
            .paso("leer permisos")?;
        // SAFETY: el token es nuestro y se cerrará una vez.
        let token = unsafe { OwnedHandle::from_raw_handle(token.0) };

        if leer_token(&token, TokenIsAppContainer)?.first() != Some(&1) {
            return Err(ErrorJaula::Comprobar("AppContainer"));
        }
        let datos = leer_token(&token, TokenAppContainerSid)?;
        // SAFETY: Windows rellenó el búfer (alineado a 8) con esta estructura; el SID
        // apunta dentro de `datos`, que sigue vivo.
        let mismo = unsafe {
            let info = &*datos.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>();
            !info.TokenAppContainer.is_invalid() && EqualSid(info.TokenAppContainer, sid.0).is_ok()
        };
        if !mismo {
            return Err(ErrorJaula::Comprobar("identidad AppContainer"));
        }
        if abre_lo_comun(&token)? {
            return Err(ErrorJaula::Comprobar("modo LPAC"));
        }
        // El primer campo de TOKEN_GROUPS es el número de elementos.
        let capacidades = leer_token(&token, TokenCapabilities)?;
        // SAFETY: Windows rellenó el búfer con esta estructura y tantos elementos como dice.
        let tiene = unsafe {
            let g = capacidades.as_ptr().cast::<TOKEN_GROUPS>();
            std::slice::from_raw_parts(
                (&raw const (*g).Groups).cast::<SID_AND_ATTRIBUTES>(),
                (*g).GroupCount as usize,
            )
        };
        // Exactamente los pedidos: ni uno más.
        let igual = |a: &SID_AND_ATTRIBUTES, b: &SID_AND_ATTRIBUTES| {
            // SAFETY: ambos SID siguen vivos: uno en `capacidades` y otro en `permisos`.
            unsafe { EqualSid(a.Sid, b.Sid) }.is_ok()
        };
        if tiene.len() != permisos.lista.len()
            || !tiene
                .iter()
                .all(|t| permisos.lista.iter().any(|p| igual(t, p)))
        {
            return Err(ErrorJaula::Comprobar("sin permisos de más"));
        }

        let mut dentro = BOOL::default();
        // SAFETY: accesos vivos y puntero de salida válido.
        unsafe { IsProcessInJob(proceso, Some(h(&self._job)), &mut dentro) }
            .paso("leer Job Object")?;
        if !dentro.as_bool() {
            return Err(ErrorJaula::Comprobar("Job Object"));
        }
        if self.politica(ProcessChildProcessPolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("sin procesos hijos"));
        }
        if self.politica(ProcessDynamicCodePolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("sin código dinámico"));
        }
        if self.politica(ProcessImageLoadPolicy)? & 0b111 != 0b111 {
            return Err(ErrorJaula::Comprobar("origen de las DLL"));
        }
        if self.politica(ProcessExtensionPointDisablePolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("sin puntos de extensión"));
        }
        if self.politica(ProcessControlFlowGuardPolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("solo saltos válidos"));
        }
        if self.politica(ProcessStrictHandleCheckPolicy)? & 0b11 != 0b11 {
            return Err(ErrorJaula::Comprobar("accesos estrictos"));
        }
        if self.politica(ProcessFontDisablePolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("sin fuentes ajenas"));
        }
        if cfg.extra & SIN_WIN32K != 0 && self.politica(ProcessSystemCallDisablePolicy)? & 1 == 0 {
            return Err(ErrorJaula::Comprobar("sin sistema gráfico"));
        }
        Ok(())
    }

    fn politica(&self, cual: PROCESS_MITIGATION_POLICY) -> Result<u32, ErrorJaula> {
        let mut valor = 0u32;
        // SAFETY: las políticas consultadas ocupan exactamente un u32 de indicadores.
        unsafe {
            GetProcessMitigationPolicy(
                h(&self.proceso),
                cual,
                (&raw mut valor).cast(),
                size_of::<u32>(),
            )
        }
        .paso("leer mitigaciones")?;
        Ok(valor)
    }

    fn prestar(&self, origen: HANDLE, permiso: u32) -> Result<u64, ErrorJaula> {
        let mut destino = HANDLE::default();
        // SAFETY: origen y procesos vivos. Se conceden solo los permisos de `permiso`,
        // y el acceso resultante pertenece al proceso aislado.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                origen,
                h(&self.proceso),
                &mut destino,
                permiso,
                false,
                DUPLICATE_HANDLE_OPTIONS(0),
            )
        }
        .paso("prestar acceso")?;
        Ok(destino.0 as u64)
    }

    /// Presta un acceso de solo lectura al archivo ya abierto. Quien lo recibe
    /// podría averiguar cómo se llama, pero no abrir nada más ni contárselo a nadie.
    pub fn prestar_lectura(&self, archivo: &File) -> Result<u64, ErrorJaula> {
        self.prestar(HANDLE(archivo.as_raw_handle()), FILE_GENERIC_READ.0)
    }

    /// Presta el derecho a escribir datos en un archivo ya creado, y nada más: ni
    /// leerlo, ni renombrarlo, ni borrarlo, ni cambiar sus permisos.
    pub fn prestar_escritura(&self, archivo: &File) -> Result<u64, ErrorJaula> {
        let permiso = FILE_WRITE_DATA.0 | SYNCHRONIZE.0;
        self.prestar(HANDLE(archivo.as_raw_handle()), permiso)
    }

    pub fn prestar_memoria(&self, memoria: &MemoriaCompartida) -> Result<u64, ErrorJaula> {
        self.prestar(memoria.acceso(), FILE_MAP_WRITE.0)
    }

    /// Espera al final. `None` si sigue vivo al agotarse el tiempo.
    pub fn esperar(&self, ms: u32) -> Option<u32> {
        // SAFETY: el proceso está vivo como objeto mientras exista `self`.
        unsafe {
            if WaitForSingleObject(h(&self.proceso), ms) != WAIT_OBJECT_0 {
                return None;
            }
            let mut codigo = 0;
            GetExitCodeProcess(h(&self.proceso), &mut codigo).ok()?;
            Some(codigo)
        }
    }

    pub fn terminar(&self) {
        // SAFETY: solo afecta al proceso que creamos nosotros.
        unsafe {
            let _ = TerminateProcess(h(&self.proceso), 1);
            WaitForSingleObject(h(&self.proceso), 5000);
        }
    }
}

/// Si el proceso podría abrir algo permitido a todas las apps aisladas corrientes. En modo
/// LPAC no debe poder. Windows no ofrece otra forma de preguntarlo.
fn abre_lo_comun(token: &OwnedHandle) -> Result<bool, ErrorJaula> {
    const LEER: u32 = 1;
    let mut copia = HANDLE::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut privilegios = PRIVILEGE_SET::default();
    let mut largo = size_of::<PRIVILEGE_SET>() as u32;
    let (mut concedido, mut puede) = (0u32, BOOL::default());
    let nada = GENERIC_MAPPING::default();
    // SAFETY: todos los punteros de salida son válidos y tienen el tamaño declarado. La
    // copia del token pasa a un propietario y el descriptor se libera una sola vez.
    unsafe {
        DuplicateToken(h(token), SecurityIdentification, &mut copia).paso("leer permisos")?;
        let copia = OwnedHandle::from_raw_handle(copia.0);
        // Pueden leerlo todos (WD) y todas las apps aisladas corrientes (AC).
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from("O:SYG:SYD:(A;;0x1;;;WD)(A;;0x1;;;AC)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .paso("comprobar el modo LPAC")?;
        let r = AccessCheck(
            descriptor,
            h(&copia),
            LEER,
            &nada,
            Some(&mut privilegios),
            &mut largo,
            &mut concedido,
            &mut puede,
        );
        LocalFree(Some(HLOCAL(descriptor.0)));
        r.paso("comprobar el modo LPAC")?;
    }
    Ok(puede.as_bool())
}

/// Lee un dato del token en un búfer alineado a 8 bytes.
fn leer_token(token: &OwnedHandle, clase: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, ErrorJaula> {
    let mut bytes = 0u32;
    // SAFETY: la primera llamada solo pregunta el tamaño; la segunda recibe un búfer
    // con al menos ese tamaño.
    unsafe {
        let _ = GetTokenInformation(h(token), clase, None, 0, &mut bytes);
        let mut datos = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
        let capacidad = (datos.len() * 8) as u32;
        GetTokenInformation(
            h(token),
            clase,
            Some(datos.as_mut_ptr().cast()),
            capacidad,
            &mut bytes,
        )
        .paso("leer permisos")?;
        Ok(datos)
    }
}
