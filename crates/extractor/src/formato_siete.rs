//! 7z. Los archivos se comprimen juntos en bloques, que se leen de principio a fin.
use crate::*;
use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Error, Password};

const MEMORIA_KIB: usize = (DICCIONARIO_MAX >> 10) as usize;
const HASTA_1970: i64 = 11_644_473_600;

fn fallo(e: &Error) -> FalloExtractor {
    match e {
        Error::PasswordRequired => FalloExtractor::Cifrado,
        Error::MaybeBadPassword(_) => FalloExtractor::ClaveIncorrecta,
        Error::MaxMemLimited { .. } => FalloExtractor::DemasiadaMemoria,
        Error::UnsupportedCompressionMethod(_)
        | Error::Unsupported(_)
        | Error::ExternalUnsupported
        | Error::UnsupportedVersion { .. } => FalloExtractor::MetodoNoAdmitido,
        _ => FalloExtractor::Danado,
    }
}

fn abrir(lector: &mut Lector, clave: Option<&Secreto>) -> Resultado<(Archive, Password)> {
    let clave = clave.map_or_else(Password::empty, |c| Password::new(c.revelar()));
    let a = Archive::read_with_memory_limit(lector, &clave, MEMORIA_KIB).map_err(|e| fallo(&e))?;
    Ok((a, clave))
}

fn clase(e: &ArchiveEntry) -> Clase {
    const ENLACE_WINDOWS: u32 = 0x400;
    const LLEVA_MODO_UNIX: u32 = 0x8000;
    let atributos = if e.has_windows_attributes {
        e.windows_attributes
    } else {
        0
    };
    let unix = if atributos & LLEVA_MODO_UNIX != 0 {
        clase_unix(atributos >> 16)
    } else {
        None
    };
    match unix {
        _ if e.is_anti_item => Clase::Especial,
        _ if atributos & ENLACE_WINDOWS != 0 => Clase::Enlace,
        Some(c @ (Clase::Enlace | Clase::Especial)) => c,
        _ if e.is_directory => Clase::Carpeta,
        _ => Clase::Archivo,
    }
}

pub fn listar(
    mut lector: Lector,
    clave: Option<&Secreto>,
    salida: &Salida,
    max: u32,
) -> Resultado<()> {
    let (archivo, _) = abrir(&mut lector, clave)?;
    if archivo.files.len() > max as usize {
        return Err(FalloExtractor::DemasiadosElementos);
    }
    for (i, e) in archivo.files.iter().enumerate() {
        let ticks = u64::from(e.last_modified_date) / 10_000_000;
        let fecha = i64::try_from(ticks).ok().map(|s| s - HASTA_1970);
        salida.anotar(
            &Novedad::Entrada(Entrada {
                nombre: recortar(e.name.clone()),
                bytes: Some(e.size),
                clase: clase(e),
                cifrado: archivo.is_file_encrypted(i),
                modificado: fecha.filter(|_| e.has_last_modified_date),
                hora_local: false,
            }),
            false,
        );
    }
    Ok(())
}

pub fn trabajar(
    mut lector: Lector,
    clave: Option<&Secreto>,
    rx: Receiver<Trabajo>,
    c: &Contador,
    salida: &Arc<Salida>,
) -> Resultado<()> {
    let (archivo, clave) = abrir(&mut lector, clave)?;
    let cierres = Cierres::nuevos(salida);
    let mut bloque = vec![0; BLOQUE];
    let anunciar = |indice, r| {
        if !contar(salida, indice, r) {
            salir(1);
        }
    };
    let mut pendiente = rx.recv().ok();
    while let Some(t) = pendiente.take() {
        let i = t.indice as usize;
        let grupo = archivo.stream_map.file_block_index.get(i);
        let Some(grupo) = *grupo.ok_or(FalloExtractor::Protocolo)? else {
            // Archivo vacío: no pertenece a ningún bloque.
            drop(t);
            anunciar(i as u32, Ok(0));
            pendiente = rx.recv().ok();
            continue;
        };
        let cifrado = archivo.is_file_encrypted(i);
        if cifrado && clave.is_empty() {
            return Err(FalloExtractor::Cifrado);
        }
        // 7z no comprueba la clave: si es mala, el contenido parece dañado.
        let segun_clave = |f| match f {
            FalloExtractor::Danado if cifrado => FalloExtractor::ClaveIncorrecta,
            f => f,
        };
        let lee = BlockDecoder::new_with_memory_limit(
            hilos(&archivo, grupo, &lector),
            MEMORIA_KIB,
            grupo,
            &archivo,
            &clave,
            &mut lector,
        );
        let mut n = archivo.stream_map.block_first_file_index[grupo];
        let fin = n + lee.entry_count();
        pendiente = Some(t);
        let r = lee.for_each_entries(&mut |e, origen| {
            let este = n;
            n += 1;
            let Some(t) = pendiente.take_if(|t| t.indice as usize == este) else {
                descartar(origen, salida, &mut bloque)?;
                return Ok(true);
            };
            let r = cierres.copiar(origen, t, Some(e.size), c, salida, &mut bloque);
            if let Err(f) = r {
                anunciar(este as u32, Err(segun_clave(f)));
            }
            pendiente = rx.recv().ok();
            if r.is_err() {
                return Err(Error::ChecksumVerificationFailed);
            }
            Ok(pendiente
                .as_ref()
                .is_some_and(|t| (n..fin).contains(&(t.indice as usize))))
        });
        // Lo que quede de un bloque roto tampoco se puede recuperar.
        if let Err(e) = r {
            let f = segun_clave(fallo(&e));
            while let Some(t) = pendiente.take_if(|t| (t.indice as usize) < fin) {
                let indice = t.indice;
                drop(t);
                anunciar(indice, Err(f));
                pendiente = rx.recv().ok();
            }
        } else if pendiente
            .as_ref()
            .is_some_and(|t| (t.indice as usize) < fin)
        {
            return Err(FalloExtractor::Protocolo);
        }
    }
    cierres.terminar();
    Ok(())
}

/// Tamaño comprimido y descomprimido del mayor de los primeros tramos independientes de
/// un flujo LZMA2. Solo mira las cabeceras de los trozos.
fn tramo(lector: &Lector, mut pos: u64, fin: u64) -> Option<(u64, u64)> {
    const MIRAR: usize = 3;
    let (mut mayor, mut este) = ((0, 0), (0u64, 0u64));
    let mut tramos = 0;
    while pos < fin {
        let mut b = [0; 6];
        let n = lector.leer_en(&mut b, pos).ok()?;
        let control = b[0];
        if control == 0 && n > 0 {
            break;
        }
        if n < b.len() {
            return None;
        }
        if control >= 0xE0 || control == 1 {
            tramos += 1;
            if tramos > MIRAR {
                break;
            }
            este = (0, 0);
        }
        let grande = u64::from(u16::from_be_bytes([b[1], b[2]])) + 1;
        let (junto, suelto) = match control {
            1 | 2 => (3 + grande, grande),
            0x80.. => (
                u64::from(u16::from_be_bytes([b[3], b[4]])) + if control >= 0xC0 { 7 } else { 6 },
                (u64::from(control & 0x1F) << 16) + grande,
            ),
            _ => return None,
        };
        este = (este.0 + junto, este.1 + suelto);
        mayor = (este.0.max(mayor.0), este.1.max(mayor.1));
        if mayor.1 > MEMORIA_HILOS {
            break;
        }
        pos += junto;
    }
    (tramos > 0).then_some(mayor)
}

/// Hilos para un bloque. Solo LZMA2 se puede repartir, y cada tramo ocupa memoria: si no
/// caben, se lee con uno, que gasta poco.
fn hilos(archivo: &Archive, grupo: usize, lector: &Lector) -> u32 {
    let calcular = || {
        let b = archivo.blocks.get(grupo)?;
        let lzma2 = b.coders.iter().find(|c| c.encoder_method_id() == [0x21])?;
        // Formato 7z: un byte con la potencia de dos y su mitad.
        let p = u32::from(*lzma2.properties().first()?).min(39);
        let diccionario = u64::from(2 | (p & 1)) << (p / 2 + 11);
        let primero = *archivo
            .stream_map
            .block_first_pack_stream_index()
            .get(grupo)?;
        let antes = archivo.pack_sizes().get(..primero)?;
        let junto = *archivo.pack_sizes().get(primero)?;
        let inicio = antes
            .iter()
            .try_fold(32u64.checked_add(archivo.pack_pos())?, |a, n| {
                a.checked_add(*n)
            })?;
        let suelto = b.get_unpack_size();
        // Lo peor que puede pasar es tener el bloque entero en memoria.
        let entero = junto.checked_add(suelto)?;
        let mayor = tramo(lector, inicio, inicio.checked_add(junto)?);
        let (tramos, por_tramo) = match mayor {
            Some((c, d)) if d > 0 => (suelto.div_ceil(d), c + d),
            _ => (u64::MAX, u64::MAX),
        };
        (2..=nucleos().min(16) as u64)
            .rev()
            .filter(|n| *n <= tramos)
            .find(|n| {
                let ocupa = por_tramo.saturating_mul(n + 2).min(entero);
                ocupa.saturating_add(n * diccionario) <= MEMORIA_HILOS
            })
    };
    calcular().unwrap_or(1) as u32
}
