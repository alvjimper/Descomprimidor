//! Pone el icono, la versión y el permiso «sin administrador» (`scripts/recursos.py`).
fn main() {
    let r = concat!(env!("CARGO_MANIFEST_DIR"), "\\..\\..\\recursos\\app.res");
    println!("cargo:rerun-if-changed={r}");
    println!("cargo:rustc-link-arg-bin=Descomprimidor={r}");
}
