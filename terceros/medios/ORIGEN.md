FFmpeg 9.0.3 y dav1d 1.5.5, recortados a los formatos que admite la app y compilados con `compilar.sh` y `medios.c`.
Sin red, sin acceso a otros archivos y sin tarjeta gráfica: la DLL solo usa KERNEL32 y bcrypt.
SHA-256 de medios.dll: d290394a6fe2b1e21445566ac3e3d66ab7d0d68bdc295f37c053077a3e113d35

Código fuente original, sin cambios:
- https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz (firma de FFmpeg comprobada: FCF986EA15E6E293A5644F10B4322F04D67658D8)
  SHA-256 ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da
- https://downloads.videolan.org/pub/videolan/dav1d/1.5.5/dav1d-1.5.5.tar.xz
  SHA-256 ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e

Herramientas: Visual Studio 2022, Git Bash, Python, ninja, make, NASM 3.02 y Meson 1.12.1.

Licencias: FFmpeg, LGPL 2.1 o posterior (`licenses/ffmpeg.txt`); dav1d, BSD de dos cláusulas (`licenses/dav1d.txt`).
Se puede sustituir `medios.dll` por otra compilada con una versión modificada: basta con cambiar aquí su huella.
