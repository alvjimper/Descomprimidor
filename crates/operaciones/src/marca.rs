//! Marca de Windows de «descargado de Internet» (Zone.Identifier).
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const INTERNET: u8 = 3;

/// Cuanto mayor, menos fiable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Marca(u8);

fn flujo(ruta: &Path) -> PathBuf {
    let mut r = ruta.as_os_str().to_owned();
    r.push(":Zone.Identifier");
    r.into()
}

impl Marca {
    pub fn leer(ruta: &Path) -> io::Result<Option<Self>> {
        let archivo = match fs::File::open(flujo(ruta)) {
            Ok(a) => a,
            // Sin marca, o en un disco que no las admite (FAT).
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let mut datos = Vec::new();
        archivo.take(4096).read_to_end(&mut datos)?;
        Ok(Some(Self::interpretar(&datos)))
    }

    /// Una marca ilegible se trata como «de Internet», que es lo más prudente.
    fn interpretar(datos: &[u8]) -> Self {
        let texto: String = datos
            .iter()
            .filter(|b| b.is_ascii_graphic() || **b == b'\n')
            .map(|b| *b as char)
            .collect();
        let zona = texto
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("zoneid=")?.parse().ok())
            .filter(|z| *z <= 4);
        Self(zona.unwrap_or(INTERNET))
    }

    /// Solo se copia la zona: la dirección de descarga podría contener datos privados.
    pub fn poner(self, ruta: &Path) -> io::Result<()> {
        fs::write(
            flujo(ruta),
            format!("[ZoneTransfer]\r\nZoneId={}\r\n", self.0),
        )
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn interpreta_marcas() {
        for (t, z) in [
            (&b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://x/"[..], 3),
            (b"[ZoneTransfer]\r\nZoneId = 4", 4),
            (b"[ZoneTransfer]\r\nZoneId=0", 0),
            (b"[\0Z\0o\0n\0e\0]\0\n\0Z\0o\0n\0e\0I\0d\0=\x004\0", 4),
            (b"basura", 3),
            (b"ZoneId=99", 3),
            (b"", 3),
        ] {
            assert_eq!(Marca::interpretar(t), Marca(z));
        }
    }
}
