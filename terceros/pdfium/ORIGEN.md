PDFium chromium/8230, sin JavaScript (V8) ni XFA.
Origen: https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8230/pdfium-win-x64.tgz
SHA-256 del paquete: 87e9e231c61305fb571cd18e2fa19f9d95a2f3604bd2214a82153da9bfaebdfa
SHA-256 de pdfium.dll: 1e87882fd4e480fc1ced12d6fb5c1b39f0d920f00a228832422cc8bbc128cb8f

El archivo de esta carpeta es el original. `scripts/preparar.ps1` comprueba su huella y, en la copia de `dist`,
cambia dos nombres: GDI32.dll y USER32.dll pasan a ser NOGDI.dll (`crates/sin-graficos`), con funciones vacías.
Así PDFium funciona en la jaula estricta, sin sistema gráfico.
