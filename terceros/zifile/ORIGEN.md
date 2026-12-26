Partes adaptadas de ZiFile (licencia MIT, véase LICENSE), revisión
488a8a8da309581d331a278e5c43efcab2b5aa3f de https://github.com/ax2/zifile

- `crates/politica/src/nombres.rs`: parte de `zifile-core/src/path_policy.rs` (reglas de rutas).
- `crates/operaciones/src/destino.rs`: parte de `zifile-core/src/archive.rs`
  (colisiones de nombres, renombrado y comprobación de enlaces en el destino).
- `crates/extractor/src/main.rs`: copia con límites, basada en `copy_limited`.
