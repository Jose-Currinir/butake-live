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
    /// Si alguien usa la imagen (preview visible, emisión o grabación). Si
    /// no, el reloj y el audio siguen pero la imagen no se decodifica.
    pub active: Arc<AtomicBool>,
}

impl Default for VideoControl {
    fn default() -> Self {
        Self::new(Arc::new(AtomicBool::new(true)))
    }
}

impl VideoControl {
    pub fn new(active: Arc<AtomicBool>) -> Self {
        Self { audio: Arc::new(AudioInput::default()), looping: AtomicBool::new(true), active }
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

/// Cómo acabó (un tramo de) una pasada.
enum PassEnd {
    /// Llegó al final: lo que dura la pasada (`None` si no salió nada).
    Finished(Option<Duration>),
    /// Cambió si se usa la imagen: la pasada sigue en `at` (posición en el
    /// archivo) con o sin imagen. `audio_at`: hasta dónde ya se entregó el audio.
    Switch { at: Duration, audio_at: Duration },
    Cancelled,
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
    // Duración y audio, una vez: sin duración no se puede retomar a mitad y
    // la imagen se decodifica siempre.
    let (duration, has_audio) = match Pass::open(path, false).or_else(|_| Pass::open(path, true)) {
        Ok(pass) => (pass.duration().filter(|d| *d < MAX_PTS).unwrap_or_default(), pass.has_audio()),
        Err(_) => (Duration::ZERO, true),
    };
    let mut failures = 0u32;
    let mut origin = Instant::now() + START_LEAD;
    let mut resume: Option<(Duration, Duration)> = None;
    while !cancelled.load(Ordering::Relaxed) {
        // El primer fotograma da el tamaño de la fuente, y un vídeo sin bucle
        // que está a punto de acabar deja su último fotograma.
        let needs_image = || {
            duration.is_zero()
                || control.active.load(Ordering::Relaxed)
                || slot.generation() == 0
                || (!control.looping.load(Ordering::Relaxed)
                    && duration.saturating_sub(origin.elapsed()) <= Duration::from_millis(300))
        };
        let with_video = needs_image();
        let (start, audio_from) = resume.take().unwrap_or_default();
        let end = if !start.is_zero() && start >= duration && !duration.is_zero() {
            PassEnd::Finished(Some(duration))
        } else if !with_video && !has_audio {
            wait_inactive(origin, duration, &needs_image, cancelled)
        } else {
            match Pass::open(path, with_video) {
                Ok(mut pass) => {
                    if !pass.seek(start) {
                        log::warn!("Vídeo {path}: no se pudo saltar a {:.2} s", start.as_secs_f64());
                    }
                    run_pass(&mut pass, origin, audio_from, slot, control, cancelled, &needs_image, with_video)
                }
                Err(error) => {
                    if failures == 0 {
                        log::warn!("{error}");
                    }
                    PassEnd::Finished(None)
                }
            }
        };
        let length = match end {
            PassEnd::Cancelled => return,
            PassEnd::Switch { at, audio_at } => {
                let now = if needs_image() { "se retoma" } else { "deja de decodificarse" };
                log::info!("Vídeo: la imagen {now} en {:.2} s", at.as_secs_f64());
                resume = Some((at, audio_at));
                continue;
            }
            // Retomada a mitad, puede no quedar nada que leer: no es un fallo.
            PassEnd::Finished(None) if !start.is_zero() => duration,
            PassEnd::Finished(None) => {
                // Un archivo que no se puede leer ahora puede volver: se
                // reintenta cada vez más espaciado (hasta 30 s).
                failures += 1;
                let wait = Duration::from_secs((1u64 << failures.min(5)).min(30));
                if !super::sys::sleep_unless(cancelled, wait) {
                    return;
                }
                origin = Instant::now() + START_LEAD;
                continue;
            }
            PassEnd::Finished(Some(length)) => length,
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

/// Sin imagen que decodificar ni audio: sólo corre el reloj hasta el final de
/// la pasada o hasta que vuelva a usarse la imagen.
fn wait_inactive(origin: Instant, duration: Duration, needs_image: &impl Fn() -> bool, cancelled: &AtomicBool) -> PassEnd {
    while !cancelled.load(Ordering::Relaxed) {
        let elapsed = Instant::now().saturating_duration_since(origin);
        if needs_image() {
            return PassEnd::Switch { at: elapsed, audio_at: elapsed };
        }
        if elapsed >= duration {
            return PassEnd::Finished(Some(duration));
        }
        std::thread::sleep(MAX_WAIT);
    }
    PassEnd::Cancelled
}

/// Reproduce (lo que queda de) una pasada con el reloj empezando en `origin`.
/// El audio anterior a `audio_from` ya se entregó y se salta. Si cambia si se
/// usa la imagen (distinto de `with_video`), se para para seguir en otro
/// lector (ver `PassEnd::Switch`).
#[allow(clippy::too_many_arguments)]
fn run_pass(
    pass: &mut Pass,
    origin: Instant,
    audio_from: Duration,
    slot: &FrameSlot,
    control: &VideoControl,
    cancelled: &AtomicBool,
    needs_image: &impl Fn() -> bool,
    with_video: bool,
) -> PassEnd {
    let mut end = Duration::ZERO;
    let mut produced = false;
    let mut last_video: Option<Duration> = None;
    let mut frame_step = Duration::from_millis(33);
    let mut audio_at = audio_from;
    while let Some(sample) = pass.next() {
        if cancelled.load(Ordering::Relaxed) {
            return PassEnd::Cancelled;
        }
        if needs_image() != with_video {
            let at = Instant::now().saturating_duration_since(origin);
            return PassEnd::Switch { at, audio_at: audio_at.max(at) };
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
                    return PassEnd::Cancelled;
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
                let length = Duration::from_secs_f64(frames as f64 / f64::from(rate));
                end = end.max(pts + length);
                // Ya entregado en el tramo anterior (al retomar a mitad).
                if pts + length <= audio_from {
                    produced = true;
                    continue;
                }
                let due = origin + pts;
                if !wait_until(due.checked_sub(AUDIO_LEAD).unwrap_or(due), cancelled) {
                    return PassEnd::Cancelled;
                }
                control.audio.push_resampled(frames, rate, Some(due), |i| {
                    let frame = &samples[i * channels..];
                    if channels == 1 { [frame[0]; 2] } else { [frame[0], frame[1]] }
                });
                audio_at = audio_at.max(pts + length);
                produced = true;
            }
        }
    }
    // Espera a que acabe el último fotograma antes de la siguiente vuelta.
    if produced && !wait_until(origin + end, cancelled) {
        return PassEnd::Cancelled;
    }
    PassEnd::Finished(produced.then_some(end))
}
