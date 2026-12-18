# Ejecutar desde la raíz tras compilar con cargo build --release.
param(
    [ValidateRange(3, 3600)][int]$Seconds = 10,
    [switch]$FullHD,
    [switch]$Av1
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path 'target/release/midulive.exe').Path
$dir = New-Item -ItemType Directory -Force 'dist/performance'
$codec = if ($Av1) { 'AV1' } else { 'H.264' }
$size = if ($FullHD) { '1080p60' } else { '720p30' }
$lines = @("### $codec $size", '', '| Vista previa | Hardware | FPS de render | FPS codificados | CPU % | Pico MB | Retrasados | Fallidos | BGRA ms/frame |', '|---|---|---|---|---|---|---|---|---|')
foreach ($mode in 'preview','no-preview','preview-bgra') {
    $file = Join-Path $dir.FullName "$codec-$size-$mode.json"
    if (Test-Path $file) { Remove-Item $file }
    $options = @('--selftest','--secs',"$Seconds",'--benchmark-report',("`"$file`""))
    if ($FullHD) { $options += '--1080p60' }
    if ($Av1) { $options += '--av1' }
    if ($mode -eq 'preview-bgra') { $options += '--preview-bgra' }
    if ($mode -eq 'no-preview') { $options += '--no-preview' }
    $p = Start-Process -FilePath $exe -ArgumentList $options -PassThru
    if (!$p.WaitForExit(($Seconds + 90) * 1000)) {
        $p.Kill()
        throw "Tiempo agotado en $mode"
    }
    if ($p.ExitCode -ne 0) { throw "Error $($p.ExitCode) en $mode con $codec" }
    $data = Get-Content -Raw $file | ConvertFrom-Json
    $first = $data.samples[0]
    $last = $data.samples[-1]
    if ($data.samples.Count -ne $Seconds -or $last.codec -ne $codec -or
        $last.encoded -le $first.encoded -or $last.failed -gt 0 -or $data.record_bytes -le 0 -or
        ($null -ne $data.preview_size) -ne ($mode -ne 'no-preview') -or
        ($mode -eq 'preview-bgra' -and $data.bgra.frames -lt 2) -or ($Av1 -and !$last.hardware)) {
        throw "Grabación o métricas inválidas en $file"
    }
    # La primera muestra establece la referencia de CPU y el contador inicial.
    $steady = $data.samples | Select-Object -Skip 1
    $fps = [math]::Round(($last.encoded - $first.encoded) / ($last.elapsed_s - $first.elapsed_s), 2)
    $render = [math]::Round(($steady | Measure-Object render_fps -Average).Average, 2)
    $cpu = [math]::Round(($steady | Measure-Object cpu_percent -Average).Average, 1)
    $peak = [math]::Round(($data.samples | Measure-Object memory_mb -Maximum).Maximum, 1)
    $bgra = if ($data.bgra) { [math]::Round($data.bgra.mean_ms, 2) } else { '-' }
    $lines += "| $mode | $($last.hardware) | $render | $fps | $cpu | $peak | $($last.lagged) | $($last.failed) | $bgra |"
}
$lines
if ($env:GITHUB_STEP_SUMMARY) { $lines | Add-Content $env:GITHUB_STEP_SUMMARY }
