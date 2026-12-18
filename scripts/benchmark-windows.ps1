# Ejecutar desde la raíz tras compilar con cargo build --release.
param(
    [ValidateRange(3, 3600)][int]$Seconds = 10,
    [switch]$FullHD,
    [switch]$Av1,
    [switch]$MultiSource,
    [string]$FFmpeg = 'ffmpeg'
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path 'target/release/midulive.exe').Path
$dir = New-Item -ItemType Directory -Force 'dist/performance'
$codec = if ($Av1) { 'AV1' } else { 'H.264' }
if ($MultiSource) { $FullHD = $true }
$size = if ($FullHD) { '1080p60' } else { '720p30' }
if ($MultiSource) {
    $size += '-multi'
    $fixtures = New-Item -ItemType Directory -Force 'target/benchmark-clips'
    $main = Join-Path $fixtures.FullName 'main.mp4'
    $pip = Join-Path $fixtures.FullName 'pip.mp4'
    & $FFmpeg -y -v error -f lavfi -i 'testsrc2=size=1280x720:rate=60' -f lavfi -i 'sine=frequency=440:sample_rate=48000' -t 16 -c:v libx264 -preset veryfast -crf 24 -pix_fmt yuv420p -c:a aac $main
    if ($LASTEXITCODE) { throw 'No se pudo crear el vídeo principal' }
    & $FFmpeg -y -v error -f lavfi -i 'testsrc=size=640x360:rate=30' -t 16 -c:v libx264 -preset veryfast -crf 24 -pix_fmt yuv420p $pip
    if ($LASTEXITCODE) { throw 'No se pudo crear el segundo vídeo' }
}
if (!$Av1 -and $env:MIDULIVE_H264_FAST -eq '1') { $size += '-fast' }
$lines = @("### $codec $size", '', '| Vista previa | Hardware | FPS de render | FPS codificados | CPU % | Pico MB | Retrasados | Fallidos | BGRA ms/frame | Ciclo p95 ms | Fuera de plazo |', '|---|---|---|---|---|---|---|---|---|---|---|')
foreach ($mode in 'preview','no-preview','preview-bgra') {
    $file = Join-Path $dir.FullName "$codec-$size-$mode.json"
    if (Test-Path $file) { Remove-Item $file }
    $options = @('--selftest','--secs',"$Seconds",'--benchmark-report',("`"$file`""))
    if ($FullHD) { $options += '--1080p60' }
    if ($MultiSource) {
        $options += @('--video',("`"$main`""),'--second-video',("`"$pip`""),'--chat','500','--countdown')
    }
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
        $last.encoded -le $first.encoded -or (!$MultiSource -and $last.failed -gt 0) -or $data.record_bytes -le 0 -or
        ($null -ne $data.preview_size) -ne ($mode -ne 'no-preview') -or
        ($mode -eq 'preview-bgra' -and $data.bgra.frames -lt 2) -or ($Av1 -and !$last.hardware)) {
        throw "Grabación o métricas inválidas en $file"
    }
    if ($MultiSource) {
        if ($data.source_count -ne 7 -or $data.target_fps -ne 60 -or $data.width -ne 1920 -or $data.height -ne 1080 -or
            $last.video_frames.Count -ne 2 -or $data.timings.frames -lt 1) { throw "Escena incompleta en $file" }
        foreach ($i in 0,1) {
            if ($last.video_frames[$i] -le $first.video_frames[$i]) { throw "Vídeo $i detenido en $file" }
        }
        if ($last.failed -or $last.lagged -or $data.timings.over_budget) {
            Write-Warning "La prueba de carga superó el presupuesto de 16,67 ms o perdió fotogramas en $mode"
        }
    }
    # La primera muestra establece la referencia de CPU y el contador inicial.
    $steady = $data.samples | Select-Object -Skip 1
    $fps = [math]::Round(($last.encoded - $first.encoded) / ($last.elapsed_s - $first.elapsed_s), 2)
    $render = [math]::Round(($steady | Measure-Object render_fps -Average).Average, 2)
    $cpu = [math]::Round(($steady | Measure-Object cpu_percent -Average).Average, 1)
    $peak = [math]::Round(($data.samples | Measure-Object memory_mb -Maximum).Maximum, 1)
    $bgra = if ($data.bgra) { [math]::Round($data.bgra.mean_ms, 2) } else { '-' }
    $p95 = [math]::Round($data.timings.total.p95_ms, 2)
    $lines += "| $mode | $($last.hardware) | $render | $fps | $cpu | $peak | $($last.lagged) | $($last.failed) | $bgra | $p95 | $($data.timings.over_budget)/$($data.timings.frames) |"
}
$lines
if ($env:GITHUB_STEP_SUMMARY) { $lines | Add-Content $env:GITHUB_STEP_SUMMARY }
