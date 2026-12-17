# Compila Butake Live en Windows y deja el instalador para publicarlo:
#
#   dist\ButakeLive-X.Y.Z-windows-x64-setup.exe          el instalador
#   dist\ButakeLive-X.Y.Z-windows-x64-setup.exe.sha256   su suma
#
# Necesita Rust (MSVC), NASM e Inno Setup 6 (iscc). Para buscar
# actualizaciones, compila con BUTAKE_LIVE_REPO=owner/repo en el entorno.
#
#   powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'No se encontró la versión en Cargo.toml' }

# Con $ErrorActionPreference = 'Stop', Select-String sobre un archivo que no
# existe aborta aunque lleve -ErrorAction SilentlyContinue: se mira antes.
$twitchInEnvFile = (Test-Path .env.local) -and (Select-String -Path .env.local -Pattern '^BUTAKE_LIVE_TWITCH_CLIENT_ID=.+' -Quiet)
if (-not $env:BUTAKE_LIVE_TWITCH_CLIENT_ID -and -not $twitchInEnvFile) {
    Write-Warning 'Sin BUTAKE_LIVE_TWITCH_CLIENT_ID integrado: el Client ID de Twitch se pega en Ajustes → Cuentas y seguridad'
}

if (-not $env:BUTAKE_LIVE_REPO) {
    Write-Warning 'Sin BUTAKE_LIVE_REPO (owner/repo): esta compilación no buscará actualizaciones'
}

$nasm = 'C:\Program Files\NASM'
if (Test-Path $nasm) { $env:PATH = "$nasm;$env:PATH" }
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo build falló' }

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    foreach ($dir in @("${env:ProgramFiles(x86)}\Inno Setup 6", "$env:ProgramFiles\Inno Setup 6", "$env:LOCALAPPDATA\Programs\Inno Setup 6")) {
        if (Test-Path "$dir\ISCC.exe") { $iscc = "$dir\ISCC.exe"; break }
    }
}
if (-not $iscc) { throw 'No se encontró Inno Setup 6 (ISCC.exe). Instálalo con: winget install JRSoftware.InnoSetup' }

New-Item -ItemType Directory -Force dist | Out-Null
& $iscc "/DAppVersion=$version" "/DNumericVersion=$(($version -split '-')[0])" resources\windows\butake-live.iss
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup falló' }

$setup = "dist\ButakeLive-$version-windows-x64-setup.exe"
$hash = (Get-FileHash -Algorithm SHA256 $setup).Hash.ToLower()
Set-Content -NoNewline -Encoding ascii "$setup.sha256" "$hash  ButakeLive-$version-windows-x64-setup.exe`n"
Write-Host "Listo: $setup"
Write-Host "SHA-256: $hash"
