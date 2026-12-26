# Compila y reúne los programas en la carpeta "dist".
# Las apps aisladas no pueden leer tu carpeta de usuario, así que se da permiso de
# SOLO LECTURA sobre "dist" (y nada más) a las apps aisladas de Windows.
# Con -Rapido compila sin optimizar del todo: sirve para probar, no para medir.
param([switch]$Rapido)
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$dist = Join-Path $raiz 'dist'
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$compilado = Join-Path $raiz $(if ($Rapido) { 'target\rapido' } else { 'target' })
$mas = @(if ($Rapido) { '--config', 'profile.release.lto=false', '--config', 'profile.release.codegen-units=16' })
# Los programas no guardan las rutas de este ordenador, que llevan el nombre de usuario.
$librerias = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$mas += '--config', "target.x86_64-pc-windows-msvc.rustflags=['''--remap-path-prefix=$librerias=cargo''','''--remap-path-prefix=$raiz=app''']"
& $cargo build --release --workspace --locked --manifest-path (Join-Path $raiz 'Cargo.toml') --target-dir $compilado @mas
if ($LASTEXITCODE) { throw 'No se pudo compilar' }

New-Item -ItemType Directory -Force $dist | Out-Null
# S-1-15-2-1: apps aisladas. S-1-15-2-2: apps aisladas en modo estricto (LPAC).
& icacls.exe $dist /grant '*S-1-15-2-1:(OI)(CI)RX' '*S-1-15-2-2:(OI)(CI)RX' /Q | Out-Null
if ($LASTEXITCODE) { throw 'No se pudieron asignar los permisos' }
foreach ($p in 'visor', 'visor-simple', 'extractor', 'descomprimir', 'Descomprimidor') {
    $exe = Join-Path $compilado "release\$p.exe"
    Copy-Item $exe $dist -Force
}
$medios = Join-Path $raiz 'terceros\medios\medios.dll'
$esperado = (Select-String -Path (Join-Path $raiz 'terceros\medios\ORIGEN.md') -Pattern 'medios\.dll: ([0-9a-f]{64})').Matches[0].Groups[1].Value
if ((Get-FileHash $medios -Algorithm SHA256).Hash -ne $esperado) { throw 'medios.dll no coincide con su huella' }
Copy-Item $medios $dist -Force
$dll = Join-Path $raiz 'terceros\pdfium\pdfium.dll'
$esperado = (Select-String -Path (Join-Path $raiz 'terceros\pdfium\ORIGEN.md') -Pattern 'pdfium\.dll: ([0-9a-f]{64})').Matches[0].Groups[1].Value
if ((Get-FileHash $dll -Algorithm SHA256).Hash -ne $esperado) { throw 'pdfium.dll no coincide con su huella' }
# PDFium pide GDI32 y USER32 a Windows. Se le dan a cambio las funciones vacías de NOGDI.dll
# (crates/sin-graficos): solo se cambian esos dos nombres.
Copy-Item (Join-Path $compilado 'release\NOGDI.dll') $dist -Force
$letras = [Text.Encoding]::GetEncoding(28591)
$pdfium = $letras.GetString([IO.File]::ReadAllBytes($dll))
foreach ($n in "GDI32.dll`0", "USER32.dll`0") {
    if ($pdfium.Split([string[]]@($n), 'None').Count -ne 2) { throw "pdfium.dll no contiene $n una sola vez" }
    $pdfium = $pdfium.Replace($n, 'NOGDI.dll'.PadRight($n.Length, [char]0))
}
[IO.File]::WriteAllBytes((Join-Path $dist 'pdfium.dll'), $letras.GetBytes($pdfium))
