"""Reúne las licencias de todo lo que va dentro de los programas.
Uso: python -I scripts/licencias.py <archivo de salida>"""
import html, json, pathlib, re, subprocess, sys
raiz = pathlib.Path(__file__).resolve().parent.parent
cargo = pathlib.Path.home() / ".cargo/bin/cargo.exe"
T = "x86_64-pc-windows-msvc"
correr = lambda *a: subprocess.run([cargo, *a, "--offline", "--locked"], cwd=raiz, check=True, capture_output=True, encoding="utf8").stdout
usadas = set()
for p in ("app", "operaciones", "extractor", "visor", "visor-simple", "sin-graficos", "instalador"):
    for l in correr("tree", "-p", p, "-e", "normal,no-proc-macro", "--target", T, "--prefix", "none", "--format", "{p}").splitlines():
        if l.strip(): usadas.add(tuple(l.replace(" (*)", "").split()[:2]))
paquetes = [p for p in json.loads(correr("metadata", "--format-version", "1", "--filter-platform", T))["packages"] if (p["name"], "v" + p["version"]) in usadas and pathlib.Path(p["manifest_path"]).parent.parent != raiz / "crates"]
textos, faltan, lista = {}, [], []
def anotar(quien, carpeta, extra=()):
    fs = [f for f in sorted(carpeta.iterdir()) if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE"))] + list(extra)
    for f in fs:
        texto = f.read_text("utf8", errors="replace").replace("\r\n", "\n")
        if f.suffix == ".html": texto = re.sub(r"\n\s*\n+", "\n\n", html.unescape(re.sub(r"<style.*?</style>|<[^>]+>", "", texto, flags=re.S)))
        textos.setdefault(texto.strip(), []).append(quien)
    return bool(fs)
for p in sorted(paquetes, key=lambda p: p["name"]):
    n = f'{p["name"]} {p["version"]}'
    lista.append(f'{n}: {p["license"] or "véase su texto"}  {p["repository"] or ""}'.rstrip())
    c = pathlib.Path(p["manifest_path"]).parent
    # Las letras de la ventana llevan sus licencias junto a cada una.
    if not anotar(n, c, sorted((c / "fonts").glob("*.txt")) if (c / "fonts").is_dir() else ()): faltan.append(f'{n}, de {", ".join(a.split(" <")[0] for a in p["authors"]) or "sus autores"}')
pdf = raiz / "terceros/pdfium"
lista += [f"PDFium {pdf.joinpath('VERSION').read_text().replace(chr(10), ' ').strip()}: BSD y otras, abajo", "ZiFile (partes): MIT"]
anotar("PDFium y lo que incluye", pdf, sorted(f for f in (pdf / "licenses").rglob("*") if f.is_file()))
medios = raiz / "terceros/medios"
lista += ["FFmpeg 9.0.3: LGPL 2.1 o posterior; código y forma de compilarlo en https://github.com/alvjimper/Descomprimidor (terceros/medios)", "dav1d 1.5.5: BSD de dos cláusulas"]
anotar("FFmpeg", medios, [medios / "licenses/ffmpeg.txt"])
anotar("dav1d", medios, [medios / "licenses/dav1d.txt"])
anotar("ZiFile (partes de la extracción)", raiz / "terceros/zifile")
s = "Descomprimidor usa estas piezas de otras personas. Gracias a todas.\n\n" + "\n".join(lista)
if faltan: s += "\n\nEstas indican su licencia, pero no incluyen el texto en su paquete; es uno de los de abajo:\n" + "\n".join(faltan)
for t, q in textos.items(): s += "\n\n" + "=" * 90 + "\n" + ", ".join(sorted(set(q))) + "\n" + "=" * 90 + "\n\n" + t
pathlib.Path(sys.argv[1]).write_text(s + "\n", "utf8")
print(len(lista), "piezas;", len(textos), "textos; sin texto propio:", len(faltan), faltan)
raras = [l for l in lista if any(x in l for x in ("GPL", "véase", "SSPL", "CC-BY-NC"))]
print("para mirar:", raras)
