//! TAR. Se recorre de principio a fin, así que se atiende en orden y en un hilo.
use crate::*;
use tar::{Archive, Entries, Entry, EntryType};

const DANADO: FalloExtractor = FalloExtractor::Danado;
type Abrir<R> = fn(&mut Archive<R>) -> io::Result<Entries<'_, R>>;

/// Un tar y la forma de recorrerlo: saltando dentro del archivo o leyéndolo todo.
pub struct Tar<R: Read>(Archive<R>, Abrir<R>);

pub fn con_saltos(lector: Lector) -> Tar<Lector> {
    Tar(Archive::new(lector), Archive::entries_with_seek)
}
pub fn seguido<R: Read>(origen: R) -> Tar<R> {
    Tar(Archive::new(origen), Archive::entries)
}

/// Notas generales que añade, por ejemplo, git: no son archivos.
fn es_nota<R: Read>(e: &Entry<R>) -> bool {
    e.header().entry_type().is_pax_global_extensions()
}

pub fn listar<R: Read>(mut tar: Tar<R>, salida: &Salida, max: u32) -> Resultado<R> {
    let mut n = 0u32;
    for e in (tar.1)(&mut tar.0).map_err(|_| DANADO)? {
        let e = e.map_err(|_| DANADO)?;
        if es_nota(&e) {
            continue;
        }
        n += 1;
        if n > max {
            return Err(FalloExtractor::DemasiadosElementos);
        }
        let nombre = String::from_utf8_lossy(&e.path_bytes()).into_owned();
        let clase = match e.header().entry_type() {
            EntryType::Directory => Clase::Carpeta,
            // Los tar antiguos marcan las carpetas solo con la barra final.
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                if nombre.ends_with('/') {
                    Clase::Carpeta
                } else {
                    Clase::Archivo
                }
            }
            EntryType::Symlink | EntryType::Link => Clase::Enlace,
            _ => Clase::Especial,
        };
        salida.anotar(
            &Novedad::Entrada(Entrada {
                nombre: recortar(nombre),
                bytes: Some(e.size()),
                clase,
                cifrado: false,
                modificado: e.header().mtime().ok().and_then(|m| i64::try_from(m).ok()),
                hora_local: false,
            }),
            false,
        );
    }
    Ok(tar.0.into_inner())
}

pub fn trabajar<R: Read>(
    mut tar: Tar<R>,
    rx: Receiver<Trabajo>,
    c: &Contador,
    salida: &Arc<Salida>,
) -> Resultado<R> {
    let cierres = Cierres::nuevos(salida);
    let mut entradas = (tar.1)(&mut tar.0).map_err(|_| DANADO)?;
    let mut siguiente = 0u32;
    let mut bloque = vec![0; BLOQUE];
    for t in rx {
        if t.indice < siguiente {
            return Err(FalloExtractor::Protocolo);
        }
        let mut e = loop {
            let e = entradas.next().ok_or(DANADO)?.map_err(|_| DANADO)?;
            if es_nota(&e) {
                continue;
            }
            siguiente += 1;
            if siguiente > t.indice {
                break e;
            }
        };
        let (indice, esperados) = (t.indice, Some(e.size()));
        if let Err(f) = cierres.copiar(&mut e, t, esperados, c, salida, &mut bloque)
            && !contar(salida, indice, Err(f))
        {
            salir(1);
        }
    }
    cierres.terminar();
    Ok(tar.0.into_inner())
}
