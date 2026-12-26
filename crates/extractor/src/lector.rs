//! Lectura del comprimido desde varios hilos a la vez. Cada copia tiene su propia
//! posición y su propio búfer; el archivo se comparte.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::fs::FileExt;
use std::sync::Arc;

const BUFER: usize = 128 << 10;

/// Un trozo del comprimido y la posición donde empieza dentro del conjunto.
#[derive(Clone)]
struct Trozo(Arc<Origen>, u64);

enum Origen {
    Archivo(File),
    Memoria(Vec<u8>),
}
impl Origen {
    fn leer(&self, destino: &mut [u8], pos: u64) -> io::Result<usize> {
        match self {
            Self::Archivo(a) => a.seek_read(destino, pos),
            Self::Memoria(m) => {
                let resto = usize::try_from(pos).ok().and_then(|p| m.get(p..));
                (&mut resto.unwrap_or_default()).read(destino)
            }
        }
    }
}

pub struct Lector {
    /// Nunca vacío. Se leen como si fueran un solo archivo.
    trozos: Arc<Vec<Trozo>>,
    largo: u64,
    pos: u64,
    bufer: Vec<u8>,
    /// Posición en el archivo del primer byte de `bufer`.
    inicio: u64,
}

impl Lector {
    pub fn nuevo(archivos: Vec<File>) -> io::Result<Self> {
        let (mut trozos, mut largo) = (Vec::with_capacity(archivos.len()), 0u64);
        for a in archivos {
            let n = a.metadata()?.len();
            trozos.push(Trozo(Arc::new(Origen::Archivo(a)), largo));
            largo = largo.checked_add(n).ok_or(io::ErrorKind::InvalidData)?;
        }
        Ok(Self::de(trozos, largo))
    }

    fn de(trozos: Vec<Trozo>, largo: u64) -> Self {
        Self {
            trozos: Arc::new(trozos),
            largo,
            pos: 0,
            bufer: Vec::new(),
            inicio: 0,
        }
    }

    /// Cada fragmento por su lado, para los formatos que los numeran por dentro.
    pub fn fragmentos(&self) -> Vec<Self> {
        let finales = self.trozos.iter().skip(1).map(|t| t.1).chain([self.largo]);
        self.trozos
            .iter()
            .zip(finales)
            .map(|(t, fin)| Self::de(vec![Trozo(t.0.clone(), 0)], fin - t.1))
            .collect()
    }

    /// Dónde empieza cada fragmento dentro del conjunto.
    pub fn inicios(&self) -> Vec<u64> {
        self.trozos.iter().map(|t| t.1).collect()
    }

    pub fn largo(&self) -> u64 {
        self.largo
    }

    /// El mismo comprimido con unos bytes más al final, que solo están en memoria.
    pub fn con_cola(&self, cola: Vec<u8>) -> io::Result<Self> {
        let largo = self.largo.checked_add(cola.len() as u64);
        let mut trozos = self.trozos.to_vec();
        trozos.push(Trozo(Arc::new(Origen::Memoria(cola)), self.largo));
        Ok(Self::de(trozos, largo.ok_or(io::ErrorKind::InvalidData)?))
    }

    /// Lee del trozo que toque: puede devolver menos de lo pedido.
    fn leer_trozo(&self, destino: &mut [u8], pos: u64) -> io::Result<usize> {
        if pos >= self.largo {
            return Ok(0);
        }
        // El último que empieza ahí o antes: así se saltan los vacíos.
        let i = self.trozos.partition_point(|t| t.1 <= pos);
        match self.trozos.get(i.wrapping_sub(1)) {
            Some(t) => t.0.leer(destino, pos - t.1),
            None => Ok(0),
        }
    }

    /// Lee unos pocos bytes de cualquier sitio, sin mover la posición.
    pub fn leer_en(&self, destino: &mut [u8], pos: u64) -> io::Result<usize> {
        let mut leidos = 0;
        while let Some(resto) = destino.get_mut(leidos..).filter(|r| !r.is_empty()) {
            match self.leer_trozo(resto, pos.saturating_add(leidos as u64))? {
                0 => break,
                n => leidos += n,
            }
        }
        Ok(leidos)
    }

    pub fn terminado(&self) -> bool {
        self.pos >= self.largo
    }
}

impl Clone for Lector {
    fn clone(&self) -> Self {
        Self {
            trozos: self.trozos.clone(),
            largo: self.largo,
            pos: self.pos,
            bufer: Vec::new(),
            inicio: 0,
        }
    }
}

impl Read for Lector {
    fn read(&mut self, destino: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.largo || destino.is_empty() {
            return Ok(0);
        }
        let dentro = |s: &Self| {
            let d = usize::try_from(s.pos.checked_sub(s.inicio)?).ok()?;
            (d < s.bufer.len()).then_some(d)
        };
        let d = match dentro(self) {
            Some(d) => d,
            None if destino.len() >= BUFER => {
                let n = self.leer_trozo(destino, self.pos)?;
                self.pos += n as u64;
                return Ok(n);
            }
            None => {
                let mut bufer = std::mem::take(&mut self.bufer);
                bufer.resize(BUFER, 0);
                let n = self.leer_trozo(&mut bufer, self.pos)?;
                bufer.truncate(n);
                self.bufer = bufer;
                self.inicio = self.pos;
                0
            }
        };
        let disponible = &self.bufer[d..];
        let n = disponible.len().min(destino.len());
        destino[..n].copy_from_slice(&disponible[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Lector {
    fn seek(&mut self, a: SeekFrom) -> io::Result<u64> {
        let nueva = match a {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => self.largo.checked_add_signed(n),
        };
        self.pos = nueva.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn equivale_a_leer_de_memoria() {
        let datos: Vec<u8> = (0..400_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let ruta = std::env::temp_dir().join(format!("lector-{}.tmp", std::process::id()));
        std::fs::write(&ruta, &datos).unwrap();
        let mut a = Lector::nuevo(vec![File::open(&ruta).unwrap()]).unwrap();
        comparar(&mut a, &datos);
        // Los mismos datos en fragmentos desiguales, uno de ellos vacío, y con cola.
        let cortes = [0, 1, 1, 130_000, 131_073, 399_990];
        let rutas: Vec<_> = (0..cortes.len())
            .map(|i| ruta.with_extension(format!("{i}")))
            .collect();
        for (i, r) in rutas.iter().enumerate() {
            let fin = cortes.get(i + 1).copied().unwrap_or(399_995);
            std::fs::write(r, &datos[cortes[i]..fin]).unwrap();
        }
        let archivos = rutas.iter().map(|r| File::open(r).unwrap()).collect();
        let partes = Lector::nuevo(archivos).unwrap();
        let largos: Vec<_> = partes.fragmentos().iter().map(Lector::largo).collect();
        assert_eq!(largos, [1, 0, 129_999, 1_073, 268_917, 5]);
        let mut c = partes.con_cola(datos[399_995..].to_vec()).unwrap();
        comparar(&mut c, &datos);
        let mut x = [0; 200];
        assert_eq!(c.leer_en(&mut x, 399_900).unwrap(), 100);
        assert_eq!(x[..100], datos[399_900..]);
        drop((a, partes, c));
        for r in rutas.iter().chain([&ruta]) {
            std::fs::remove_file(r).unwrap();
        }
    }

    fn comparar(a: &mut Lector, datos: &[u8]) {
        let mut b = io::Cursor::new(datos);
        for (mover, largo) in [
            (0, 10),
            (100, 200_000),
            (-150_000, 7),
            (131_000, 90_000),
            (300_000, 5),
        ] {
            let salto = SeekFrom::Current(mover);
            assert_eq!(a.seek(salto).unwrap(), b.seek(salto).unwrap());
            let (mut x, mut y) = (vec![], vec![]);
            (&mut *a).take(largo).read_to_end(&mut x).unwrap();
            (&mut b).take(largo).read_to_end(&mut y).unwrap();
            assert!(x == y);
        }
    }
}
