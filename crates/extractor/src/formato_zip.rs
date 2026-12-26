//! ZIP, con varios hilos.
use crate::*;
use zip::result::ZipError;

pub type Zip = zip::ZipArchive<Lector>;

fn fallo(e: ZipError) -> FalloExtractor {
    match e {
        ZipError::InvalidPassword => FalloExtractor::ClaveIncorrecta,
        ZipError::CompressionMethodNotSupported(_) => FalloExtractor::MetodoNoAdmitido,
        ZipError::UnsupportedArchive(_) => FalloExtractor::MetodoNoAdmitido,
        _ => FalloExtractor::Danado,
    }
}

fn num(d: &[u8], desde: usize, largo: usize) -> Resultado<u64> {
    let b = desde
        .checked_add(largo)
        .and_then(|fin| d.get(desde..fin))
        .ok_or(FalloExtractor::Danado)?;
    Ok(b.iter().rev().fold(0, |n, b| (n << 8) | u64::from(*b)))
}

/// Un ZIP dividido en `.z01`, `.z02`… `.zip` anota cada posición contando desde el principio
/// de su fragmento, y la librería no lo entiende. Se le da un índice nuevo, en memoria, con las
/// posiciones contadas desde el principio del conjunto. `None` si no está dividido así.
fn reunir(lector: &Lector, max: u32) -> Resultado<Option<Lector>> {
    const TOPE_16: u64 = 0xFFFF;
    const TOPE_32: u64 = 0xFFFF_FFFF;
    /// Lo que ocupa el índice en memoria.
    const INDICE_MAX: u64 = 256 << 20;
    let inicios = lector.inicios();
    if inicios.len() < 2 {
        return Ok(None);
    }
    let leer = |pos: u64, n: u64| -> Resultado<Vec<u8>> {
        let n = usize::try_from(n).map_err(|_| FalloExtractor::DemasiadaMemoria)?;
        let mut v = vec![0; n];
        if lector.leer_en(&mut v, pos).ok() != Some(n) {
            return Err(FalloExtractor::Danado);
        }
        Ok(v)
    };
    // El final: 22 bytes y un comentario de hasta 65535.
    let largo = lector.largo().min(22 + TOPE_16);
    let base_cola = lector.largo() - largo;
    let cola = leer(base_cola, largo)?;
    let Some(f) = (0..cola.len().saturating_sub(21)).rev().find(|i| {
        cola[*i..].starts_with(b"PK\x05\x06")
            && num(&cola, i + 20, 2).is_ok_and(|n| n as usize == cola.len() - i - 22)
    }) else {
        return Err(FalloExtractor::VariosVolumenes);
    };
    let absoluta = |disco: u64, pos: u64| -> Resultado<u64> {
        usize::try_from(disco)
            .ok()
            .and_then(|d| inicios.get(d))
            .and_then(|i| i.checked_add(pos))
            .filter(|p| *p < lector.largo())
            .ok_or(FalloExtractor::VariosVolumenes)
    };
    let (mut ultimo, mut disco) = (num(&cola, f + 4, 2)?, num(&cola, f + 6, 2)?);
    let (mut total, mut bytes) = (num(&cola, f + 10, 2)?, num(&cola, f + 12, 4)?);
    let mut pos = num(&cola, f + 16, 4)?;
    if let Some(l) = f.checked_sub(20)
        && cola[l..].starts_with(b"PK\x06\x07")
    {
        let e = leer(absoluta(num(&cola, l + 4, 4)?, num(&cola, l + 8, 8)?)?, 56)?;
        if !e.starts_with(b"PK\x06\x06") {
            return Err(FalloExtractor::Danado);
        }
        (ultimo, disco) = (num(&e, 16, 4)?, num(&e, 20, 4)?);
        (total, bytes, pos) = (num(&e, 32, 8)?, num(&e, 40, 8)?, num(&e, 48, 8)?);
    }
    if ultimo == 0 {
        // Cortado sin más: las posiciones ya cuentan desde el principio.
        return Ok(None);
    }
    if ultimo + 1 != inicios.len() as u64 {
        return Err(FalloExtractor::VariosVolumenes);
    }
    if total > u64::from(max) {
        return Err(FalloExtractor::DemasiadosElementos);
    }
    if bytes > INDICE_MAX {
        return Err(FalloExtractor::DemasiadaMemoria);
    }
    let viejo = leer(absoluta(disco, pos)?, bytes)?;
    let mut nuevo = Vec::with_capacity(viejo.len() + 128);
    let mut resto = viejo.as_slice();
    for _ in 0..total {
        if !resto.starts_with(b"PK\x01\x02") {
            return Err(FalloExtractor::Danado);
        }
        let largo_de = |i| num(resto, i, 2).map(|n| n as usize);
        let fin_nombre = 46 + largo_de(28)?;
        let fin_extra = fin_nombre + largo_de(30)?;
        let fin = fin_extra + largo_de(32)?;
        let (grande, comprimido) = (num(resto, 24, 4)?, num(resto, 20, 4)?);
        let (mut disco, mut pos) = (num(resto, 34, 2)?, num(resto, 42, 4)?);
        let ficha = resto.get(..fin).ok_or(FalloExtractor::Danado)?;
        // De los datos añadidos solo se rehace el de tamaños y posiciones grandes.
        let (mut extra, mut z64) = (&ficha[fin_nombre..fin_extra], [].as_slice());
        let mut otros = Vec::new();
        while extra.len() >= 4 {
            let n = 4 + num(extra, 2, 2)? as usize;
            let campo = extra.get(..n).ok_or(FalloExtractor::Danado)?;
            if num(campo, 0, 2)? == 1 {
                z64 = &campo[4..];
            } else {
                otros.extend_from_slice(campo);
            }
            extra = &extra[n..];
        }
        let mut z = Vec::with_capacity(28);
        for v in [grande, comprimido] {
            if v == TOPE_32 {
                z.extend_from_slice(z64.get(..8).ok_or(FalloExtractor::Danado)?);
                z64 = &z64[8..];
            }
        }
        if pos == TOPE_32 {
            pos = num(z64, 0, 8)?;
            z64 = &z64[8..];
        }
        if disco == TOPE_16 {
            disco = num(z64, 0, 4)?;
        }
        z.extend_from_slice(&absoluta(disco, pos)?.to_le_bytes());
        let extra_nuevo = u16::try_from(otros.len() + z.len() + 4)
            .map_err(|_| FalloExtractor::Danado)?
            .to_le_bytes();
        nuevo.extend_from_slice(&ficha[..30]);
        nuevo.extend_from_slice(&extra_nuevo);
        nuevo.extend_from_slice(&ficha[32..34]);
        nuevo.extend_from_slice(&[0, 0]);
        nuevo.extend_from_slice(&ficha[36..42]);
        nuevo.extend_from_slice(&[0xFF; 4]);
        nuevo.extend_from_slice(&ficha[46..fin_nombre]);
        nuevo.extend_from_slice(&[1, 0, z.len() as u8, 0]);
        nuevo.extend_from_slice(&z);
        nuevo.extend_from_slice(&otros);
        nuevo.extend_from_slice(&ficha[fin_extra..]);
        resto = &resto[fin..];
    }
    // El final, en su versión para tamaños grandes, que vale para todos.
    let (inicio, bytes) = (lector.largo(), nuevo.len() as u64);
    nuevo.extend_from_slice(b"PK\x06\x06");
    nuevo.extend_from_slice(&44u64.to_le_bytes());
    nuevo.extend_from_slice(&[45, 0, 45, 0]);
    nuevo.extend_from_slice(&[0; 8]);
    for n in [total, total, bytes, inicio] {
        nuevo.extend_from_slice(&n.to_le_bytes());
    }
    nuevo.extend_from_slice(b"PK\x06\x07\0\0\0\0");
    nuevo.extend_from_slice(&(inicio + bytes).to_le_bytes());
    nuevo.extend_from_slice(&1u32.to_le_bytes());
    nuevo.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    nuevo.extend_from_slice(&[0xFF; 12]);
    nuevo.extend_from_slice(&[0, 0]);
    lector
        .con_cola(nuevo)
        .map(Some)
        .map_err(|_| FalloExtractor::Danado)
}

pub fn abrir(lector: Lector, max: u32) -> Resultado<Zip> {
    let lector = match reunir(&lector, max)? {
        Some(l) => l,
        None => lector,
    };
    let zip = Zip::new(lector).map_err(fallo)?;
    if zip.len() > max as usize {
        return Err(FalloExtractor::DemasiadosElementos);
    }
    Ok(zip)
}

pub fn listar(zip: &mut Zip, salida: &Salida) -> Resultado<()> {
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(fallo)?;
        let clase = match clase_unix(e.unix_mode().unwrap_or(0)) {
            _ if e.is_symlink() => Clase::Enlace,
            Some(c @ (Clase::Enlace | Clase::Especial)) => c,
            _ if e.is_dir() => Clase::Carpeta,
            _ => Clase::Archivo,
        };
        let nombre = match e.name() {
            Ok(n) => n.into_owned(),
            Err(_) => String::from_utf8_lossy(e.name_raw()).into_owned(),
        };
        salida.anotar(
            &Novedad::Entrada(Entrada {
                nombre: recortar(nombre),
                bytes: Some(e.size()),
                clase,
                cifrado: e.encrypted(),
                modificado: e.last_modified().map(|d| {
                    segundos((
                        d.year(),
                        d.month(),
                        d.day(),
                        d.hour(),
                        d.minute(),
                        d.second(),
                    ))
                }),
                hora_local: true,
            }),
            false,
        );
    }
    Ok(())
}

pub fn extraer(
    zip: &mut Zip,
    t: &mut Trabajo,
    clave: Option<&Secreto>,
    c: &Contador,
    salida: &Salida,
    bloque: &mut [u8],
) -> Resultado<u64> {
    let indice = t.indice as usize;
    let cifrado = zip.by_index_raw(indice).map_err(fallo)?.encrypted();
    // El cifrado antiguo de ZIP casi no comprueba la clave: con una equivocada, el
    // contenido sale mal y parece dañado. AES sí la comprueba.
    let dudoso = cifrado && !matches!(zip.get_aes_verification_key_and_salt(indice), Ok(Some(_)));
    extraer_uno(zip, t, cifrado, clave, c, salida, bloque).map_err(|f| match f {
        FalloExtractor::Danado if dudoso => FalloExtractor::ClaveIncorrecta,
        f => f,
    })
}

fn extraer_uno(
    zip: &mut Zip,
    t: &mut Trabajo,
    cifrado: bool,
    clave: Option<&Secreto>,
    c: &Contador,
    salida: &Salida,
    bloque: &mut [u8],
) -> Resultado<u64> {
    let indice = t.indice as usize;
    // La librería comprueba la suma de control al terminar de leer.
    let mut e = if cifrado {
        let clave = clave.ok_or(FalloExtractor::Cifrado)?;
        zip.by_index_decrypt(indice, clave.revelar().as_bytes())
    } else {
        zip.by_index(indice)
    }
    .map_err(fallo)?;
    let esperados = e.size();
    let bytes = copiar(&mut e, &mut t.destino, c, salida, bloque)?;
    if bytes != esperados {
        return Err(FalloExtractor::Danado);
    }
    Ok(bytes)
}

pub fn trabajar(
    zip: Zip,
    clave: Option<&Secreto>,
    rx: Receiver<Trabajo>,
    c: &Contador,
    salida: &Salida,
) {
    let hilos = nucleos().min(16);
    let rx = Mutex::new(rx);
    std::thread::scope(|s| {
        for _ in 0..hilos {
            let (mut zip, rx) = (zip.clone(), &rx);
            s.spawn(move || {
                let mut bloque = vec![0; BLOQUE];
                loop {
                    let t = rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(mut t) = t else { break };
                    let r = extraer(&mut zip, &mut t, clave, c, salida, &mut bloque);
                    let indice = t.indice;
                    // Se cierra antes de avisar: el principal va a comprobarlo.
                    drop(t);
                    if !contar(salida, indice, r) {
                        salir(1);
                    }
                }
            });
        }
    });
}
