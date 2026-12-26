//! Encuentra los fragmentos de un comprimido dividido, a partir de cualquiera de ellos.
//! Solo mira nombres, y solo en la carpeta de ese archivo.
use crate::{Contexto, ErrorOp, Resultado};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Los que admiten los programas que los crean.
const FRAGMENTOS_MAX: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modo {
    /// `x.zip.001`, `x.zip.002`… También con dos cifras.
    Cortado,
    /// `x.part1.rar`, `x.part2.rar`…
    Partes,
    /// `x.rar`, `x.r00`, `x.r01`…
    RarAntiguo,
    /// `x.z01`, `x.z02`… y al final `x.zip`.
    Zip,
}

#[derive(Debug)]
pub struct Conjunto {
    /// En orden.
    pub rutas: Vec<PathBuf>,
    /// Nombre del comprimido entero.
    pub nombre: String,
    /// Si por el nombre es un fragmento, aunque solo haya uno.
    pub dividido: bool,
}

fn cifras(t: &str, largos: std::ops::RangeInclusive<usize>) -> Option<u32> {
    (largos.contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit()))
        .then(|| t.parse().ok())
        .flatten()
}

/// Nombre común, modo y puesto. El último `.zip` lleva el puesto más alto.
fn leer(nombre: &str) -> Option<(&str, Modo, u32)> {
    let (base, ext) = nombre.rsplit_once('.').filter(|(b, _)| !b.is_empty())?;
    if let Some(n) = cifras(ext, 2..=4) {
        return Some((base, Modo::Cortado, n));
    }
    let e = ext.to_ascii_lowercase();
    if e == "rar" {
        let parte = base.rsplit_once('.').and_then(|(b, p)| {
            let n = p.get(..4).filter(|x| x.eq_ignore_ascii_case("part"))?;
            Some((b, cifras(&p[n.len()..], 1..=5)?))
        });
        return Some(match parte {
            Some((b, n)) => (b, Modo::Partes, n),
            None => (base, Modo::RarAntiguo, 0),
        });
    }
    if e == "zip" {
        return Some((base, Modo::Zip, u32::MAX));
    }
    let letra = *e.as_bytes().first()?;
    let n = e.get(1..).and_then(|n| cifras(n, 2..=3))?;
    match letra {
        b'z' if n > 0 => Some((base, Modo::Zip, n)),
        b'r'..=b'y' if e.len() == 3 => Some((
            base,
            Modo::RarAntiguo,
            u32::from(letra - b'r') * 100 + n + 1,
        )),
        _ => None,
    }
}

/// Si todos son fragmentos del mismo comprimido, o hay uno solo.
pub fn mismo_comprimido(rutas: &[PathBuf]) -> bool {
    let de = |r: &PathBuf| {
        let (base, modo, _) = leer(r.file_name()?.to_str()?)?;
        Some((r.parent()?.to_owned(), base.to_lowercase(), modo))
    };
    match rutas {
        [] | [_] => true,
        [uno, otros @ ..] => {
            de(uno).is_some_and(|u| otros.iter().all(|r| de(r).as_ref() == Some(&u)))
        }
    }
}

pub fn buscar(ruta: &Path) -> Resultado<Conjunto> {
    let nombre = ruta.file_name().unwrap_or_default();
    let solo = || Conjunto {
        rutas: vec![ruta.to_owned()],
        nombre: nombre.to_string_lossy().into_owned(),
        dividido: false,
    };
    let Some((base, modo, puesto)) = nombre.to_str().and_then(leer) else {
        return Ok(solo());
    };
    let carpeta = match ruta.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let clave = base.to_lowercase();
    let mut hay = BTreeMap::new();
    for e in fs::read_dir(carpeta).en("buscar los fragmentos")? {
        let e = e.en("buscar los fragmentos")?;
        let n = e.file_name();
        let Some((b, m, p)) = n.to_str().and_then(leer) else {
            continue;
        };
        if m == modo && b.to_lowercase() == clave && hay.insert(p, e.path()).is_some() {
            // `x.part1.rar` y `x.part01.rar` a la vez: no se adivina cuál es.
            return Err(ErrorOp::FragmentoRepetido(e.path()));
        }
    }
    // Puede llegar escrito de otra forma, pero lo elegido siempre cuenta.
    hay.entry(puesto).or_insert_with(|| ruta.to_owned());
    let entero = puesto == u32::MAX || (modo == Modo::RarAntiguo && puesto == 0);
    if hay.len() == 1 && entero {
        return Ok(solo());
    }
    // Se numeran desde el 1; los cortados con otras herramientas, a veces desde el 0.
    let primero = match modo {
        Modo::RarAntiguo => 0,
        Modo::Cortado if hay.contains_key(&0) => 0,
        _ => 1,
    };
    // Con tantas cifras como el que se ha elegido.
    let elegido = nombre.to_str().unwrap_or_default();
    let cifras = match modo {
        Modo::Cortado => elegido.len() - base.len() - 1,
        _ => elegido.len().saturating_sub(base.len() + ".part.rar".len()),
    };
    let falta = |n: u32| {
        let n = match modo {
            Modo::Cortado => format!("{base}.{n:0cifras$}"),
            Modo::Partes => format!("{base}.part{n:0cifras$}.rar"),
            Modo::RarAntiguo if n == 0 => format!("{base}.rar"),
            Modo::RarAntiguo => {
                let letra = char::from(b'r' + ((n - 1) / 100) as u8);
                format!("{base}.{letra}{:02}", (n - 1) % 100)
            }
            Modo::Zip if n == u32::MAX => format!("{base}.zip"),
            Modo::Zip => format!("{base}.z{n:02}"),
        };
        ErrorOp::FaltaFragmento(n)
    };
    if modo == Modo::Zip && !hay.contains_key(&u32::MAX) {
        return Err(falta(u32::MAX));
    }
    let mut rutas = Vec::new();
    for (esperado, (p, r)) in (primero..).zip(hay) {
        if esperado - primero >= FRAGMENTOS_MAX {
            return Err(ErrorOp::Limite);
        }
        if p != esperado && p != u32::MAX {
            return Err(falta(esperado));
        }
        rutas.push(r);
    }
    Ok(Conjunto {
        rutas,
        nombre: match modo {
            Modo::Cortado => base.to_owned(),
            Modo::Partes | Modo::RarAntiguo => format!("{base}.rar"),
            Modo::Zip => format!("{base}.zip"),
        },
        dividido: true,
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn encuentra_los_fragmentos() {
        let raiz = std::env::temp_dir().join(format!("fragmentos-{}", std::process::id()));
        for (caso, (nombres, abrir, esperado)) in [
            // Con cualquiera de ellos salen todos, en orden y sin contar los ajenos.
            (
                "a.zip.02 a.zip.01 a.zip b.zip.01",
                "a.zip.02",
                "a.zip.01 a.zip.02 > a.zip",
            ),
            (
                "a.7z.001 A.7Z.002 a.7z.003",
                "a.7z.001",
                "a.7z.001 A.7Z.002 a.7z.003 > a.7z",
            ),
            ("a.tar.00 a.tar.01", "a.tar.01", "a.tar.00 a.tar.01 > a.tar"),
            (
                "a.part1.rar a.part10.rar a.part2.rar",
                "a.part1.rar",
                "falta a.part3.rar",
            ),
            (
                "a.part2.rar a.part1.rar",
                "a.part2.rar",
                "a.part1.rar a.part2.rar > a.rar",
            ),
            ("a.rar a.r00 a.r01", "a.r01", "a.rar a.r00 a.r01 > a.rar"),
            ("a.r00 a.r01", "a.r01", "falta a.rar"),
            ("a.zip a.z01 a.z02", "a.z01", "a.z01 a.z02 a.zip > a.zip"),
            ("a.zip a.z02", "a.zip", "falta a.z01"),
            ("a.z01 a.z02", "a.z01", "falta a.zip"),
            ("a.zip.001 a.zip.003", "a.zip.003", "falta a.zip.002"),
            ("a.zip.002", "a.zip.002", "falta a.zip.001"),
            ("a.zip.02", "a.zip.02", "falta a.zip.01"),
            ("a.part02.rar", "a.part02.rar", "falta a.part01.rar"),
            ("a.7z.001 a.7z.01", "a.7z.001", "repetido"),
            // Los de siempre no cambian.
            ("a.zip b.z01 a.7z", "a.zip", "entero"),
            ("a.rar a.part1.rar", "a.rar", "entero"),
            ("a.7z", "a.7z", "entero"),
            ("a", "a", "entero"),
        ]
        .into_iter()
        .enumerate()
        {
            let d = raiz.join(caso.to_string());
            fs::create_dir_all(&d).unwrap();
            for n in nombres.split(' ') {
                fs::write(d.join(n), b"x").unwrap();
            }
            let r = match buscar(&d.join(abrir)) {
                Ok(c) if !c.dividido => {
                    assert_eq!(c.rutas, [d.join(abrir)]);
                    "entero".into()
                }
                Ok(c) => {
                    let v: Vec<_> = c
                        .rutas
                        .iter()
                        .map(|r| r.file_name().unwrap().to_str().unwrap())
                        .collect();
                    format!("{} > {}", v.join(" "), c.nombre)
                }
                Err(ErrorOp::FaltaFragmento(n)) => format!("falta {n}"),
                Err(ErrorOp::FragmentoRepetido(_)) => "repetido".into(),
                Err(e) => e.to_string(),
            };
            assert_eq!(r, esperado, "{nombres}");
        }
        fs::remove_dir_all(raiz).unwrap();
        let v = |t: &str| t.split(' ').map(PathBuf::from).collect::<Vec<_>>();
        assert!(mismo_comprimido(&v("a.zip")));
        assert!(mismo_comprimido(&v("a.z01 a.zip a.z02")));
        assert!(!mismo_comprimido(&v("a.zip b.zip")));
        assert!(!mismo_comprimido(&v("a.txt a.txt")));
    }
}
