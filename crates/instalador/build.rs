//! Mete en el instalador los archivos de `target/paquete`, que prepara `scripts/instalador.ps1`.
//! Sin esa carpeta se compila vacío, y al abrirlo dice que está incompleto.
use std::fmt::Write;
use std::path::Path;

fn main() {
    let raiz = concat!(env!("CARGO_MANIFEST_DIR"), "\\..\\..\\");
    for (bin, res) in [("Instalar", "instalar"), ("Desinstalar", "desinstalar")] {
        let r = format!("{raiz}recursos\\{res}.res");
        println!("cargo:rerun-if-changed={r}");
        println!("cargo:rustc-link-arg-bin={bin}={r}");
    }
    println!("cargo:rerun-if-env-changed=DESCOMPRIMIDOR_PAQUETE");
    let mut codigo = String::from("pub const ARCHIVOS: &[(&str, &[u8])] = &[\n");
    if let Ok(carpeta) = std::env::var("DESCOMPRIMIDOR_PAQUETE") {
        println!("cargo:rerun-if-changed={carpeta}");
        let mut rutas: Vec<_> = std::fs::read_dir(carpeta)
            .expect("paquete")
            .map(|e| e.expect("paquete").path())
            .collect();
        rutas.sort();
        for r in rutas {
            println!("cargo:rerun-if-changed={}", r.display());
            let nombre = r
                .file_name()
                .expect("nombre")
                .to_string_lossy()
                .into_owned();
            let _ = writeln!(
                codigo,
                "    ({nombre:?}, include_bytes!({:?})),",
                r.display().to_string()
            );
        }
    }
    codigo.push_str("];\n");
    let salida = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&salida).join("paquete.rs"), codigo).expect("paquete.rs");
}
