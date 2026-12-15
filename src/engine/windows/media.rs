//! Fuente de vídeo en Windows: decodifica un archivo con Media Foundation en su
//! propio hilo y publica cada fotograma a su hora. El audio entra en el
//! mezclador como una entrada más, al mismo reloj que la imagen.

use super::audio::AudioInput;
use super::capture::FrameSlot;
use platform::av::{Pass, Sample};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// El audio se entrega con este margen sobre su hora (el mezclador lo coloca).
const AUDIO_LEAD: Duration = Duration::from_millis(110);
/// Margen para abrir el archivo antes del primer fotograma de una pasada.
const START_LEAD: Duration = Duration::from_millis(60);
/// Espera máxima de una vez (para atender a la cancelación).
const MAX_WAIT: Duration = Duration::from_millis(20);
/// Un fotograma con más retraso que esto se salta.
const LATE: Duration = Duration::from_millis(80);
/// Más que esto (unos 115 días) sólo lo declara un archivo dañado.
const MAX_PTS: Duration = Duration::from_secs(10_000_000);

/// Ajustes que cambian sin reiniciar la reproducción.
pub struct VideoControl {
    pub audio: Arc<AudioInput>,
    pub looping: AtomicBool,
}

impl Default for VideoControl {
    fn default() -> Self {
        Self { audio: Arc::new(AudioInput::default()), looping: AtomicBool::new(true) }
    }
}

/// Reproduce mientras existe; al soltarlo se detiene.
pub struct VideoPlayer {
    cancelled: Arc<AtomicBool>,
    control: Arc<VideoControl>,
}

impl VideoPlayer {
    pub fn start(path: &str, slot: Arc<FrameSlot>, control: Arc<VideoControl>) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (path, stop, ctl) = (path.to_string(), cancelled.clone(), control.clone());
        let spawned = std::thread::Builder::new().name("butake-live-video".into()).spawn(move || {
            platform::process::set_thread_qos(platform::process::ThreadQos::UserInitiated);
            play(&path, &slot, &ctl, &stop);
        });
        if let Err(e) = spawned {
            log::warn!("No se pudo arrancar el hilo de vídeo: {e}");
        }
        Self { cancelled, control }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.control.audio.clear();
    }
}

/// Duerme hasta `until` en tramos cortos. `false` si se canceló.
fn wait_until(until: Instant, cancelled: &AtomicBool) -> bool {
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return false;
        }
        let Some(left) = until.checked_duration_since(Instant::now()) else { return true };
        std::thread::sleep(left.min(MAX_WAIT));
    }
}

fn play(path: &str, slot: &FrameSlot, control: &VideoControl, cancelled: &AtomicBool) {
    if path.is_empty() {
        return;
    }
    // Un disco externo que aún no se ha montado no deja la fuente vacía para
    // siempre: se espera a que aparezca.
    let mut warned = false;
    while !std::path::Path::new(path).is_file() {
        if !warned {
            warned = true;
            log::warn!("Vídeo no encontrado: {path}; se esperará a que aparezca");
        }
        if !super::sys::sleep_unless(cancelled, Duration::from_secs(2)) {
            return;
        }
    }
    let mut failures = 0u32;
    let mut origin = Instant::now() + START_LEAD;
    while !cancelled.load(Ordering::Relaxed) {
        let produced = match Pass::open(path, true) {
            Ok(mut pass) => run_pass(&mut pass, origin, slot, control, cancelled),
            Err(error) => {
                if failures == 0 {
                    log::warn!("{error}");
                }
                None
            }
        };
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let Some(length) = produced else {
            // Un archivo que no se puede leer ahora puede volver: se reintenta
            // cada vez más espaciado (hasta 30 s).
            failures += 1;
            let wait = Duration::from_secs((1u64 << failures.min(5)).min(30));
            if !super::sys::sleep_unless(cancelled, wait) {
                return;
            }
            origin = Instant::now() + START_LEAD;
            continue;
        };
        if failures > 0 {
            log::info!("Vídeo {path}: reproducción recuperada");
            failures = 0;
        }
        // Sin bucle: se queda el último fotograma hasta que se active o se quite la fuente.
        let paused = !control.looping.load(Ordering::Relaxed);
        while !control.looping.load(Ordering::Relaxed) {
            if !super::sys::sleep_unless(cancelled, Duration::from_millis(50)) {
                return;
            }
        }
        // La vuelta empieza justo donde acaba la anterior; si ya vamos tarde, desde ahora.
        let next = origin + length;
        let now = Instant::now();
        origin = if paused || length.is_zero() || now.saturating_duration_since(next) > Duration::from_millis(250) {
            now + START_LEAD
        } else {
            next
        };
    }
}

/// Reproduce una pasada con el reloj empezando en `origin`. Devuelve lo que
/// dura (hasta el final del último fotograma o bloque de audio), o `None` si
/// no salió nada.
fn run_pass(pass: &mut Pass, origin: Instant, slot: &FrameSlot, control: &VideoControl, cancelled: &AtomicBool) -> Option<Duration> {
    let mut end = Duration::ZERO;
    let mut produced = false;
    let mut last_video: Option<Duration> = None;
    let mut frame_step = Duration::from_millis(33);
    while let Some(sample) = pass.next() {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        match sample {
            Sample::Video { pts, image } => {
                let pts = pts.min(MAX_PTS);
                if let Some(previous) = last_video
                    && pts > previous
                {
                    frame_step = (pts - previous).min(Duration::from_millis(200));
                }
                last_video = Some(pts);
                end = end.max(pts + frame_step);
                let due = origin + pts;
                if Instant::now().saturating_duration_since(due) > LATE {
                    continue;
                }
                if !wait_until(due, cancelled) {
                    return None;
                }
                slot.publish(image);
                produced = true;
            }
            Sample::Audio { pts, samples, rate, channels } => {
                let pts = pts.min(MAX_PTS);
                let channels = channels as usize;
                let frames = samples.len() / channels.max(1);
                if frames == 0 {
                    continue;
                }
                end = end.max(pts + Duration::from_secs_f64(frames as f64 / f64::from(rate)));
                let due = origin + pts;
                if !wait_until(due.checked_sub(AUDIO_LEAD).unwrap_or(due), cancelled) {
                    return None;
                }
                control.audio.push_resampled(frames, rate, Some(due), |i| {
                    let frame = &samples[i * channels..];
                    if channels == 1 { [frame[0]; 2] } else { [frame[0], frame[1]] }
                });
                produced = true;
            }
        }
    }
    // Espera a que acabe el último fotograma antes de la siguiente vuelta.
    if produced && !wait_until(origin + end, cancelled) {
        return None;
    }
    produced.then_some(end)
}
