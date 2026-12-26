"""Dibuja el icono y prepara los datos que Windows enseña de cada programa (icono, versión y
permiso «sin administrador»). Uso: python -I scripts/recursos.py   (necesita el SDK de Windows)"""
import pathlib, re, struct, subprocess, zlib
raiz = pathlib.Path(__file__).resolve().parent.parent
r = raiz / "recursos"
version = re.search(r'^version = "(\d+)\.(\d+)\.(\d+)"', (raiz / "Cargo.toml").read_text("utf8"), re.M).groups()
VERDE, CLARO, TINTA = (0x0A, 0x6A, 0x60), (0xF6, 0xF9, 0xF8), (0x14, 0x21, 0x1E)

def dentro(x, y, x0, y0, x1, y1, radio):
    if not (x0 <= x <= x1 and y0 <= y <= y1): return False
    cx, cy = min(max(x, x0 + radio), x1 - radio), min(max(y, y0 + radio), y1 - radio)
    return (x - cx) ** 2 + (y - cy) ** 2 <= radio * radio

def punto(x, y):
    """Una hoja que sale de una caja: extraer, pero dentro de algo cerrado."""
    if dentro(x, y, .10, .46, .90, .92, .07):
        if dentro(x, y, .40, .60, .60, .68, .04): return CLARO
        return VERDE
    if dentro(x, y, .24, .08, .76, .60, .04):
        for f in (.19, .28, .37):
            if dentro(x, y, .33, f, .67, f + .035, .015): return VERDE
        return CLARO
    if dentro(x, y, .215, .055, .785, .60, .06): return VERDE
    return None

def dibujar(n, m=6):
    b = bytearray()
    for j in range(n):
        for i in range(n):
            c = [punto((i + (a + .5) / m) / n, (j + (k + .5) / m) / n) for a in range(m) for k in range(m)]
            v = [p for p in c if p]
            b += bytes([*(sum(p[q] for p in v) // len(v) for q in range(3)), 255 * len(v) // len(c)]) if v else bytes(4)
    return bytes(b)

def png(n, d):
    t = lambda k, v: struct.pack(">I", len(v)) + k + v + struct.pack(">I", zlib.crc32(k + v))
    filas = b"".join(b"\0" + d[y * n * 4:(y + 1) * n * 4] for y in range(n))
    return b"\x89PNG\r\n\x1a\n" + t(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + t(b"IDAT", zlib.compress(filas, 9)) + t(b"IEND", b"")

r.mkdir(exist_ok=True)
medidas = [16, 20, 24, 32, 40, 48, 64, 256]
imagenes = {n: dibujar(n) for n in medidas}
pngs = [png(n, imagenes[n]) for n in medidas]
pos, cab = 6 + 16 * len(medidas), struct.pack("<HHH", 0, 1, len(medidas))
for n, p in zip(medidas, pngs):
    cab += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(p), pos); pos += len(p)
(r / "icono.ico").write_bytes(cab + b"".join(pngs)); (r / "icono-256.png").write_bytes(pngs[-1])
(r / "icono-64.rgba").write_bytes(imagenes[64])
(r / "programa.manifest").write_text('''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
</assembly>
''', "utf8")
sdk = sorted(pathlib.Path(r"C:\Program Files (x86)\Windows Kits\10\bin").glob("10.*/x64/rc.exe"))[-1]
for archivo, texto in {"app": "Descomprimidor", "instalar": "Instalar Descomprimidor", "desinstalar": "Desinstalar Descomprimidor"}.items():
    v = ",".join(version) + ",0"
    rc = r / f"{archivo}.rc"
    rc.write_text(f'''1 ICON "icono.ico"
1 24 "programa.manifest"
1 VERSIONINFO
FILEVERSION {v}
PRODUCTVERSION {v}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "0C0A04B0"
    BEGIN
      VALUE "FileDescription", "{texto}"
      VALUE "ProductName", "Descomprimidor"
      VALUE "FileVersion", "{'.'.join(version)}"
      VALUE "ProductVersion", "{'.'.join(version)}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0C0A, 1200
  END
END
''', "utf8")
    subprocess.run([sdk, "/nologo", "/c65001", "/fo", r / f"{archivo}.res", rc], cwd=r, check=True); rc.unlink()
