//! Paso a `medios.dll`: FFmpeg recortado, sin red y sin forma de abrir otros archivos.
//! Es la única parte de este programa que llama a código de fuera.
use crate::accesos::Lienzo;
use crate::giro::girar;
use protocolo::{Audio, CANALES, Fallo, Medios, Respuesta};
use std::ffi::c_void;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileExt;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR, s};

const ANO_MS: i64 = 365 * 24 * 3600 * 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Que {
    Video,
    Sonido,
    Foto,
}

type Leer = unsafe extern "C" fn(*mut c_void, u64, *mut u8, i32) -> i32;
/// Igual que `Datos` en `terceros/medios/medios.c`.
#[repr(C)]
#[derive(Default)]
struct Datos {
    duracion_ms: i64,
    giro: i32,
    video: i32,
    audio: i32,
}

struct Funciones {
    abrir: unsafe extern "C" fn(Leer, *mut c_void, i64, i32, *mut *mut c_void, *mut Datos) -> i32,
    fotograma: unsafe extern "C" fn(*mut c_void, *mut u8, u64, *mut i32, *mut i32, *mut i64) -> i32,
    foto: unsafe extern "C" fn(*mut c_void, *mut u8, u64, *mut i32, *mut i32) -> i32,
    sonido: unsafe extern "C" fn(*mut c_void, *mut f32, *mut i32, *mut i64) -> i32,
    ir: unsafe extern "C" fn(*mut c_void, i64) -> i32,
}

fn cargar() -> Option<Funciones> {
    // Ruta completa junto al programa: nunca se busca la DLL en otro sitio.
    let ruta = std::env::current_exe().ok()?.with_file_name("medios.dll");
    let ruta: Vec<u16> = ruta.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `ruta` acaba en cero y vive durante la llamada. La DLL nunca se descarga. Los
    // tipos de las funciones son los que declara `medios.c`, que se entrega con el programa.
    unsafe {
        let dll = LoadLibraryExW(PCWSTR(ruta.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let f = |n: PCSTR| GetProcAddress(dll, n);
        Some(Funciones {
            abrir: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "C" fn(
                    Leer,
                    *mut c_void,
                    i64,
                    i32,
                    *mut *mut c_void,
                    *mut Datos,
                ) -> i32,
            >(f(s!("medios_abrir"))?),
            fotograma: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "C" fn(
                    *mut c_void,
                    *mut u8,
                    u64,
                    *mut i32,
                    *mut i32,
                    *mut i64,
                ) -> i32,
            >(f(s!("medios_fotograma"))?),
            foto: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "C" fn(*mut c_void, *mut u8, u64, *mut i32, *mut i32) -> i32,
            >(f(s!("medios_foto"))?),
            sonido: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "C" fn(*mut c_void, *mut f32, *mut i32, *mut i64) -> i32,
            >(f(s!("medios_sonido"))?),
            ir: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "C" fn(*mut c_void, i64) -> i32,
            >(f(s!("medios_ir"))?),
        })
    }
}

/// Lo que FFmpeg usa para leer: solo este archivo, y solo leer.
unsafe extern "C" fn leer(yo: *mut c_void, desde: u64, b: *mut u8, n: i32) -> i32 {
    let Ok(n) = usize::try_from(n) else { return -1 };
    // SAFETY: `yo` es lo que `Archivo::abrir` dejó para siempre en su sitio.
    let (archivo, largo) = unsafe { &*yo.cast::<(File, u64)>() };
    // Al final no se toca `b`: FFmpeg conserva ahí lo último leído, por si vuelve atrás.
    if desde >= *largo {
        return 0;
    }
    // SAFETY: `b` tiene sitio para `n` bytes. FFmpeg no usa ese sitio hasta que esta función termina.
    let b = unsafe {
        b.write_bytes(0, n);
        std::slice::from_raw_parts_mut(b, n)
    };
    match archivo.seek_read(b, desde) {
        Ok(n) => n as i32,
        Err(e) if e.raw_os_error() == Some(38) => 0, // ERROR_HANDLE_EOF
        Err(_) => -1,
    }
}

/// `false` si no queda nada.
fn resultado(r: i32) -> Result<bool, Fallo> {
    match r {
        1 => Ok(true),
        0 => Ok(false),
        -2 => Err(Fallo::FaltaCodec),
        -3 => Err(Fallo::ImagenDemasiadoGrande),
        _ => Err(Fallo::ArchivoNoValido),
    }
}

/// Un archivo abierto por el motor. Dura lo mismo que el proceso, así que no se cierra.
pub struct Archivo {
    f: Funciones,
    motor: *mut c_void,
    giro: u32,
    aparte: Vec<u8>,
}

impl Archivo {
    pub fn abrir(archivo: File, que: Que) -> Result<(Self, Medios), Fallo> {
        let f = cargar().ok_or(Fallo::MotorNoDisponible)?;
        let largo = archivo
            .metadata()
            .map_err(|_| Fallo::ArchivoNoValido)?
            .len();
        let yo = (archivo, largo);
        let largo = i64::try_from(largo).map_err(|_| Fallo::ArchivoNoValido)?;
        // Queda para siempre en su sitio: el motor guarda su dirección.
        let yo = Box::into_raw(Box::new(yo));
        let (mut motor, mut d) = (std::ptr::null_mut(), Datos::default());
        // SAFETY: `yo` nunca se libera y los punteros de salida son válidos.
        let r = unsafe { (f.abrir)(leer, yo.cast(), largo, que as i32, &mut motor, &mut d) };
        if !resultado(r)? || motor.is_null() {
            return Err(Fallo::ArchivoNoValido);
        }
        let medios = Medios {
            duracion_ms: if (0..=ANO_MS).contains(&d.duracion_ms) {
                d.duracion_ms as u64
            } else {
                0
            },
            video: d.video == 1,
            falta_codec_video: d.video == 2,
            audio: match d.audio {
                0 => Audio::No,
                1 => Audio::Si,
                _ => Audio::FaltaCodec,
            },
        };
        let a = Self {
            f,
            motor,
            giro: if matches!(d.giro, 90 | 180 | 270) {
                d.giro as u32
            } else {
                0
            },
            aparte: Vec::new(),
        };
        Ok((a, medios))
    }

    pub fn fotograma(&mut self, lienzo: &mut Lienzo) -> Result<Respuesta, Fallo> {
        let mut ms = 0;
        let (f, motor) = (self.f.fotograma, self.motor);
        let hay = self.dibujar(lienzo, |b, w, h| {
            // SAFETY: el motor sigue abierto y recibe el tamaño exacto de `b`.
            unsafe { f(motor, b.as_mut_ptr(), b.len() as u64, w, h, &mut ms) }
        })?;
        Ok(match hay {
            Some((ancho, alto)) => Respuesta::Imagen {
                ancho,
                alto,
                tiempo_ms: ms.max(0) as u64,
            },
            None => Respuesta::Fin,
        })
    }

    pub fn foto(&mut self, lienzo: &mut Lienzo, ancho: u32, alto: u32) -> Result<Respuesta, Fallo> {
        let medida = |v: u32| v.clamp(1, 4096) as i32;
        let max = if self.giro % 180 == 90 {
            (medida(alto), medida(ancho))
        } else {
            (medida(ancho), medida(alto))
        };
        let (f, motor) = (self.f.foto, self.motor);
        let hay = self.dibujar(lienzo, |b, w, h| {
            (*w, *h) = max;
            // SAFETY: el motor sigue abierto y recibe el tamaño exacto de `b`.
            unsafe { f(motor, b.as_mut_ptr(), b.len() as u64, w, h) }
        })?;
        let (ancho, alto) = hay.ok_or(Fallo::ArchivoNoValido)?;
        Ok(Respuesta::Imagen {
            ancho,
            alto,
            tiempo_ms: 0,
        })
    }

    /// Pide una imagen y la endereza si hace falta. Devuelve sus medidas finales.
    fn dibujar(
        &mut self,
        lienzo: &mut Lienzo,
        pedir: impl FnOnce(&mut [u8], &mut i32, &mut i32) -> i32,
    ) -> Result<Option<(u32, u32)>, Fallo> {
        let (mut w, mut h) = (0, 0);
        let sitio = if self.giro == 0 {
            lienzo.todo()
        } else {
            self.aparte.resize(lienzo.todo().len(), 0);
            &mut self.aparte
        };
        if !resultado(pedir(sitio, &mut w, &mut h))? {
            return Ok(None);
        }
        let malo = Fallo::ArchivoNoValido;
        let (w, h) = (
            u32::try_from(w).map_err(|_| malo)?,
            u32::try_from(h).map_err(|_| malo)?,
        );
        if self.giro == 0 {
            return Ok(Some((w, h)));
        }
        let destino = lienzo.imagen(w, h).ok_or(Fallo::ImagenDemasiadoGrande)?;
        let origen = &self.aparte[..destino.len()];
        girar(origen, w as usize, h as usize, self.giro, destino).ok_or(malo)?;
        Ok(Some(if self.giro == 180 { (w, h) } else { (h, w) }))
    }

    pub fn sonido(&mut self, lienzo: &mut Lienzo) -> Result<Respuesta, Fallo> {
        let b = lienzo.todo();
        let (mut cuadros, mut ms) = (i32::try_from(b.len() / (4 * CANALES)).unwrap_or(0), 0);
        // SAFETY: el motor sigue abierto. La memoria compartida empieza alineada a una página
        // y caben `cuadros` parejas de números de 32 bits.
        let r =
            unsafe { (self.f.sonido)(self.motor, b.as_mut_ptr().cast(), &mut cuadros, &mut ms) };
        Ok(if resultado(r)? {
            Respuesta::Sonido {
                cuadros: cuadros.max(0) as u32,
                tiempo_ms: ms.max(0) as u64,
            }
        } else {
            Respuesta::Fin
        })
    }

    pub fn ir(&mut self, ms: u64) -> Result<Respuesta, Fallo> {
        let ms = i64::try_from(ms).map_err(|_| Fallo::OrdenInvalida)?;
        // SAFETY: el motor sigue abierto.
        resultado(unsafe { (self.f.ir)(self.motor, ms) })?;
        Ok(Respuesta::Hecho)
    }
}
