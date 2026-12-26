# Crea "entrega\Instalar Descomprimidor.exe" con lo que haya en "dist". Antes: scripts\preparar.ps1
param([switch]$Rapido)
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$compilado = Join-Path $raiz $(if ($Rapido) { 'target\rapido' } else { 'target' })
$mas = @(if ($Rapido) { '--config', 'profile.release.lto=false', '--config', 'profile.release.codegen-units=16' })
# Los programas no guardan las rutas de este ordenador, que llevan el nombre de usuario.
$librerias = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$mas += '--config', "target.x86_64-pc-windows-msvc.rustflags=['''--remap-path-prefix=$librerias=cargo''','''--remap-path-prefix=$raiz=app''']"
$paquete = Join-Path $raiz 'target\paquete'
if (Test-Path $paquete) { Remove-Item $paquete -Recurse -Force }
New-Item -ItemType Directory $paquete | Out-Null
# Solo lo que usa la app: ni pruebas ni muestras.
foreach ($a in 'Descomprimidor.exe', 'descomprimir.exe', 'extractor.exe', 'visor.exe', 'visor-simple.exe', 'medios.dll', 'pdfium.dll', 'NOGDI.dll') {
    Copy-Item (Join-Path $raiz "dist\$a") $paquete
}
Copy-Item (Join-Path $compilado 'release\Desinstalar.exe') $paquete
Copy-Item (Join-Path $raiz 'recursos\Manual.html') $paquete
& python -I (Join-Path $PSScriptRoot 'licencias.py') (Join-Path $paquete 'Licencias.txt')
if ($LASTEXITCODE) { throw 'No se pudieron reunir las licencias' }
$env:DESCOMPRIMIDOR_PAQUETE = $paquete
& $cargo build --release --locked -p instalador --bin Instalar --manifest-path (Join-Path $raiz 'Cargo.toml') --target-dir $compilado @mas
$bien = $LASTEXITCODE -eq 0
Remove-Item Env:DESCOMPRIMIDOR_PAQUETE
if (-not $bien) { throw 'No se pudo compilar el instalador' }
$entrega = Join-Path $raiz 'entrega'
New-Item -ItemType Directory -Force $entrega | Out-Null
$exe = Join-Path $entrega 'Instalar Descomprimidor.exe'
Copy-Item (Join-Path $compilado 'release\Instalar.exe') $exe -Force
Get-Item $exe | Select-Object Name, Length
(Get-FileHash $exe -Algorithm SHA256).Hash
