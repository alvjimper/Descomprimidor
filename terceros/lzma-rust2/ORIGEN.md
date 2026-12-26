Copia de `lzma-rust2` 0.26.0 (crates.io, Apache-2.0), que descomprime XZ y 7z. Se han quitado los
ejemplos y las pruebas.

Cambios, marcados con «CAMBIO LOCAL» en `src/lzma2_reader_mt.rs` y `src/xz/reader_mt.rs`. Solo
afectan a la lectura con varios hilos:

1. **Comprueba la suma de control de cada bloque XZ.** El original, y también la 0.27.0, no lo
   hacen con varios hilos: un archivo dañado podría pasar por bueno.
2. **Tope a los bloques que hay en memoria a la vez.** El original seguía leyendo mientras
   esperaba a un bloque lento y podía gastar memoria sin límite.
3. Reserva la memoria justa para cada bloque, en vez de crecer hasta el doble.
4. `XzReaderMt::limit_memory` elige cuántos hilos caben en la memoria permitida.

`cargo audit` no revisa las copias locales: en cada versión hay que mirar a mano si hay avisos de
`lzma-rust2` y si el proyecto original ya ha corregido 1 y 2, para retirar esta copia.
