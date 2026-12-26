# Descomprimidor

App para Windows 11 que abre comprimidos y enseña su contenido **sin ejecutar nada**: cada archivo se
descomprime y se muestra en un proceso aislado, sin red y sin acceso a tus carpetas. La interfaz está en español.

- **Abre:** ZIP, 7z, RAR (solo extraer), TAR, GZ, XZ y ZST, también con contraseña o divididos en fragmentos.
- **Muestra:** PDF y texto; fotos JPG, PNG, GIF, WebP, BMP, HEIC, AVIF, JPEG XL, TIFF, ICO y DDS, y la vista previa de
  las RAW; vídeo AVI, MP4, MOV, MKV, WebM, WMV, MPG, TS y 3GP; sonido MP3, M4A, AAC, WAV, FLAC, OGG y WMA. No usa los
  códecs de Windows: lleva los suyos, y trabajan dentro de la jaula.
- **No se conecta a Internet** ni pide permisos de administrador.

El [manual](recursos/Manual.html) explica cómo se usa.

## Instalar

[Descarga el instalador](https://github.com/alvjimper/Descomprimidor/releases/latest) y ábrelo. Como no está firmado,
Windows puede avisar de «editor desconocido»: en esa página está la huella para comprobar que es el auténtico.

## Compilar

Hace falta Windows 11 x64, [Rust](https://rustup.rs) con las herramientas de C++ de Visual Studio, y
[Python 3](https://www.python.org). Descarga el repositorio y, dentro de su carpeta, ejecuta:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\preparar.ps1
```
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\instalador.ps1
```

El primero compila los programas y el segundo crea `entrega\Instalar Descomprimidor.exe`.

## Colaborar

Haz una copia del repositorio (*fork*), haz tus cambios en una rama y abre un *pull request*. Antes, comprueba que
pasan las pruebas:

```powershell
cargo clippy --workspace --all-targets -- -D warnings
```
```powershell
cargo test --workspace
```

La seguridad va por delante de la velocidad y la comodidad: los cambios no pueden debilitar el aislamiento, ejecutar
el contenido de un comprimido ni conectarse a la red. No uses malware real en las pruebas.

## Licencia

[MIT](LICENSE): puedes usar, modificar y compartir este código si conservas el aviso de licencia. Las piezas de otros
autores están en `terceros`; cada una conserva su propia licencia.
