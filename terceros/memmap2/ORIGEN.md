Copia de `memmap2` 0.9.12 (crates.io, MIT o Apache-2.0), que `rars` necesita para los RAR 2.9 a 4.

Único cambio, en `src/windows.rs`, función `map_anon`: pide memoria de lectura y escritura en vez de
memoria ejecutable. La jaula del extractor prohíbe la memoria ejecutable y no se quiere permitir.

`cargo audit` no revisa las copias locales: en cada versión hay que mirar a mano si hay avisos de
`memmap2` y si el proyecto original ya lo ha corregido, para retirar esta copia.
