//! Motor en Windows: misma API que `engine/core.rs` para que la interfaz,
//! las cuentas, el chat y la configuración funcionen igual.
//!
//! Estado: guarda la escena, el chat y los ajustes que le manda la interfaz;
//! captura el micrófono y el audio del sistema (WASAPI) hacia el `Mixer`
//! común; abre las pantallas, ventanas y cámaras de la escena (sus imágenes
//! llegan a un `FrameSlot` por captura, como en macOS), y un hilo compone cada
//! lienzo con Direct3D 11 para el preview y, al emitir o grabar, para el
//! codificador H.264 de Media Foundation. Los paquetes van a los módulos
//! comunes (`hub`, `output`, `rtmp`, `recorder`), como en macOS.
//!
//! Twitch Enhanced Broadcasting está en `enhanced_session.rs`.
//!
//! Lo que falta está en `docs/WINDOWS.md`.

use super::audio::{Mixer, SAMPLE_RATE};
use super::flv::{self, StreamInfo};
use super::governor::{ADAPT_INTERVAL, Governor};
use super::gpu::{EncoderStatus, GpuSampler, Renderer};
use super::hub::{AudioFanout, Hub};
use super::output::{BroadcastOptions, Broadcaster, OutputWorkers};
use super::recorder::Recorder;
use super::stats::DestStats;
use super::video_encoder::{KeyframeNeed, KeyframeRequester, VideoEncoder, VideoEncoderConfig};
use super::capture::{CaptureKey, FrameSlot};
use super::compositor::{Compositor, FULL_UV, Overlays, PreviewImage};
use super::overlay::ease;
use platform::render::{Fill, Quad};
use super::devices::{AudioSession, VideoSession};
use super::media::VideoControl;
use super::stats::{CanvasBitrate, FrameHealth, Levels, Stats};
use super::sys::PixelBuffer;
use platform::capture::AudioSource;
use crate::config::{
    AudioSettings, Canvas, Config, Destination, EncoderKind, H264Profile, Platform, RateControl, Scene, SourceKind,
    TransitionKind, TransitionSettings, VideoSettings,
};
use crate::i18n::tr;
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Si la interfaz no pinta el preview en este tiempo, se da por oculto.
const PREVIEW_STALE_NS: u64 = 1_500_000_000;
/// Cada cuánto se avisa a la interfaz mientras nadie pinta el preview.
const PREVIEW_POKE: Duration = Duration::from_millis(700);

#[path = "enhanced_session.rs"]
mod enhanced_session;

/// Bits de la marca de lectura para el pts en ms (unos 34 años).
const TAG_PTS_BITS: u32 = 40;

/// Marca de una lectura de NV12: pts (ms) y tick del lienzo de ese fotograma.
fn pack_tag(pts_ms: u64, index: u64) -> u64 {
    (index << TAG_PTS_BITS) | (pts_ms & ((1 << TAG_PTS_BITS) - 1))
}

fn unpack_tag(tag: u64) -> (u64, u64) {
    (tag & ((1 << TAG_PTS_BITS) - 1), tag >> TAG_PTS_BITS)
}

fn lcm(a: u64, b: u64) -> u64 {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    a / gcd(a, b).max(1) * b
}

fn ix(canvas: Canvas) -> usize {
    match canvas {
        Canvas::Main => 0,
        Canvas::Vertical => 1,
    }
}

struct Inner {
    scene: Mutex<Arc<Scene>>,
    video: Mutex<VideoSettings>,
    vertical: Mutex<Option<(u32, u32)>>,
    transition: Mutex<TransitionSettings>,
    preview_size: Mutex<[(u32, u32); 2]>,
    preview_seen_ns: AtomicU64,
    chat_messages: Mutex<Arc<Vec<crate::config::ChatMessage>>>,
    chat_highlight: Mutex<Option<Arc<crate::config::ChatHighlight>>>,
    twitch_alert: Mutex<Option<Arc<crate::config::TwitchAlert>>>,
    mixer: Arc<Mixer>,
    audio_sessions: Mutex<AudioSessions>,
    captures: Mutex<HashMap<CaptureKey, CaptureEntry>>,
    /// Se conserva para que la interfaz no vea el canal cerrado; el preview
    /// avisará por aquí cuando exista el compositor D3D11.
    preview_tx: async_channel::Sender<()>,
    /// Lienzos que la interfaz muestra (el vertical sólo si está a la vista).
    preview_canvases: Mutex<Vec<Canvas>>,
    previews: Mutex<[Option<Arc<PreviewImage>>; 2]>,
    /// Dispositivo con el que compone el compositor y muestreo del uso de GPU.
    renderer: Mutex<Renderer>,
    gpu: Mutex<GpuSampler>,
    /// Si alguien usa la imagen de las fuentes (preview visible, emisión o
    /// grabación). Los vídeos dejan de decodificar la imagen mientras no.
    consuming: Arc<std::sync::atomic::AtomicBool>,
    cpu: Mutex<CpuSampler>,
    /// Ticks que el compositor no llegó a componer mientras se emitía o grababa.
    frames_lagged: AtomicU64,
    /// Fotogramas compuestos por segundo, medidos (bits de un `f32`).
    render_fps: std::sync::atomic::AtomicU32,
    stop: std::sync::atomic::AtomicBool,
    session: Mutex<Option<Session>>,
    /// Lo que codifica el hilo del compositor: se publica al cambiar la sesión.
    encoding: Mutex<Option<Arc<Encoding>>>,
    output_workers: OutputWorkers,
    /// Twitch Enhanced Broadcasting: la configuración que se espera y su estado.
    enhanced: enhanced_session::Shared,
    stream_started: Mutex<Option<Instant>>,
    record_started: Mutex<Option<Instant>>,
    record_path: Mutex<Option<PathBuf>>,
    record_error: Mutex<Option<Arc<Mutex<Option<String>>>>>,
    /// Cambio de escena en curso.
    active_transition: Mutex<Option<Transition>>,
    /// Capturas de las demás escenas, abiertas en directo para cambiar sin espera.
    standby: Mutex<Vec<CaptureKey>>,
    /// Tamaño de la imagen de cada fuente (para el editor).
    native_sizes: Mutex<HashMap<u64, (f32, f32)>>,
    /// Dónde quedó el mensaje destacado en cada lienzo.
    chat_rects: Mutex<[Option<(f32, f32, f32, f32)>; 2]>,
    /// Destinos de la emisión: su lienzo y si son de Twitch.
    twitch_dests: Mutex<HashMap<u64, (Canvas, bool)>>,
}

/// Codificador y reparto de un lienzo.
struct Pipeline {
    encoder: Arc<VideoEncoder>,
    kind: EncoderKind,
    hub: Arc<Hub>,
    info: StreamInfo,
    /// Bitrate dinámico (`None` si está desactivado o es de la grabación).
    governor: Option<Mutex<Governor>>,
}

impl Pipeline {
    fn open(cfg: &VideoEncoderConfig, audio_kbps: u32, governed: bool) -> Result<Self> {
        let hub = Arc::new(Hub::default());
        let sink_hub = hub.clone();
        // No da nada hasta el primer fotograma: los metadatos van antes igualmente.
        let encoder = Arc::new(VideoEncoder::new(cfg, Box::new(move |pkt| sink_hub.push(&pkt)))?);
        let info = StreamInfo {
            width: cfg.width & !1,
            height: cfg.height & !1,
            fps: cfg.fps,
            video_kbps: cfg.bitrate_kbps,
            audio_kbps,
            hevc: encoder.is_hevc(),
        };
        hub.push(&flv::metadata_packet(&info));
        let governor = governed.then(|| Mutex::new(Governor::new(cfg.bitrate_kbps, 1)));
        Ok(Self { encoder, kind: cfg.kind, hub, info, governor })
    }

    fn requester(&self) -> KeyframeRequester {
        let weak = Arc::downgrade(&self.encoder);
        Arc::new(move |_, need| {
            if let Some(encoder) = weak.upgrade() {
                encoder.request(need);
            }
        })
    }
}

/// Emisión y grabación en curso: un codificador por lienzo y el audio común.
struct Session {
    /// Por lienzo: [principal, vertical].
    pipelines: [Option<Pipeline>; 2],
    /// Codificador propio de la grabación cuando su calidad no es la del directo.
    recording: Option<Pipeline>,
    /// Twitch Enhanced Broadcasting: sus calidades y su conexión.
    enhanced: Option<enhanced_session::Enhanced>,
    audio: Arc<AudioFanout>,
    started: Instant,
}

impl Session {
    fn all(&self) -> impl Iterator<Item = &Pipeline> {
        self.pipelines.iter().flatten().chain(self.recording.iter())
    }

    /// No queda nada que codificar.
    fn is_empty(&self) -> bool {
        self.all().next().is_none() && self.enhanced.is_none()
    }

    fn uses_vertical(&self) -> bool {
        self.pipelines[1].is_some() || self.enhanced.as_ref().is_some_and(|e| e.uses_vertical())
    }
}

/// Destinos de un emisor en las estadísticas.
fn add_destinations(stats: &mut Stats, broadcaster: &Broadcaster) {
    for status in broadcaster.statuses() {
        let kbps = status.kbps.load(Ordering::Relaxed);
        stats.total_kbps += kbps;
        stats.dests.push(DestStats {
            id: status.id,
            state: Some(status.state()),
            kbps,
            dropped_frames: status.dropped_frames.load(Ordering::Relaxed),
            total_frames: status.total_frames.load(Ordering::Relaxed),
        });
    }
}

/// Instantánea para el hilo del compositor: qué codificar y desde cuándo.
struct Encoding {
    started: Instant,
    targets: Vec<Target>,
}

/// Un codificador que alimenta un lienzo.
struct Target {
    canvas: Canvas,
    encoder: Arc<VideoEncoder>,
    /// Su reparto si es de la emisión (no de la grabación): está en directo
    /// mientras tiene emisor.
    hub: Option<Arc<Hub>>,
    /// Tamaño al que codifica (el del lienzo, o el de una calidad de Twitch).
    size: (u32, u32),
    /// Codifica uno de cada tantos ticks del lienzo (calidades de Twitch a menos fps).
    divisor: u32,
    /// Calidad de Twitch Enhanced: lleva lo que sólo sale en Twitch (la alerta)
    /// y sus keyframes los decide el reloj común.
    twitch: bool,
}

/// Cambio de escena en curso.
#[derive(Clone)]
struct Transition {
    from: Arc<Scene>,
    start: Instant,
    duration: Duration,
    kind: TransitionKind,
}

impl Transition {
    fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32().max(0.001)).min(1.0)
    }
}

/// Compone un lienzo: la escena (o la transición desde `from`) en una imagen.
/// Devuelve la imagen común y, si hay una alerta de Twitch, la copia con ella
/// encima y si es una prueba (sólo para el preview).
fn compose_canvas(
    compositor: &mut Compositor,
    scene: &Scene,
    from: Option<(&Scene, f32, TransitionKind)>,
    size: (u32, u32),
    overlays: &Overlays,
    clock: Instant,
    frame_for: &mut dyn FnMut(&SourceKind) -> Option<PixelBuffer>,
) -> Option<Composed> {
    compositor.begin(size, clock, overlays);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let mut drawn = None;
    let program = match from {
        None => {
            let quads = compositor.quads(scene, overlays, &mut *frame_for);
            // Nada cambió (escena quieta): el mismo fotograma, sin dibujar.
            if let Some((program, alert)) = compositor.reuse(size, &quads) {
                compositor.end();
                return Some(Composed { program, alert, fresh: false });
            }
            let program = compositor.draw(size, &quads)?;
            drawn = Some(quads);
            program
        }
        Some((from, t, TransitionKind::FadeToBlack)) => {
            let (shown, opacity) = if t < 0.5 { (from, 1.0 - ease(t * 2.0)) } else { (scene, ease(t * 2.0 - 1.0)) };
            let quads = compositor.quads(shown, overlays, &mut *frame_for);
            let image = compositor.draw(size, &quads)?;
            compositor.draw(size, &[Quad::plain(Fill::Image(image), [0.0, 0.0, w, h], FULL_UV, opacity)])?
        }
        Some((from, t, _)) => {
            let old = compositor.quads(from, overlays, &mut *frame_for);
            let old = compositor.draw(size, &old)?;
            let new = compositor.quads(scene, overlays, &mut *frame_for);
            let new = compositor.draw(size, &new)?;
            compositor.draw(
                size,
                &[
                    Quad::plain(Fill::Image(old), [0.0, 0.0, w, h], FULL_UV, 1.0),
                    Quad::plain(Fill::Image(new), [0.0, 0.0, w, h], FULL_UV, ease(t)),
                ],
            )?
        }
    };
    let alert = compositor.alert_quads().map(|(quads, test)| {
        let mut all = vec![Quad::plain(Fill::Image(program.clone()), [0.0, 0.0, w, h], FULL_UV, 1.0)];
        all.extend_from_slice(quads);
        (all, test)
    });
    let alert = alert.and_then(|(quads, test)| Some((compositor.draw(size, &quads)?, test)));
    compositor.remember(drawn.map(|quads| (size.0, size.1, quads, program.clone(), alert.clone())));
    compositor.end();
    Some(Composed { program, alert, fresh: true })
}

/// Un lienzo compuesto: el programa, la versión con la alerta de Twitch (y
/// si es una prueba) y si es nuevo o el mismo del fotograma anterior.
struct Composed {
    program: PixelBuffer,
    alert: Option<(PixelBuffer, bool)>,
    fresh: bool,
}

/// Hilo del bitrate dinámico: cada `ADAPT_INTERVAL` mira la cola de envío de
/// cada destino y ajusta el bitrate del codificador de su lienzo.
fn spawn_bitrate(weak: std::sync::Weak<Inner>) {
    let run = move || {
        loop {
            std::thread::sleep(ADAPT_INTERVAL);
            let Some(inner) = weak.upgrade() else { break };
            if inner.stop.load(Ordering::Relaxed) {
                break;
            }
            let now = Instant::now();
            // Twitch Enhanced cuya conexión se rindió: se vuelve a pedir su configuración.
            Engine { inner: inner.clone() }.revive_enhanced();
            let session = inner.session.lock();
            let Some(session) = session.as_ref() else { continue };
            enhanced_session::adapt_enhanced(session, now);
            for pipeline in session.pipelines.iter().flatten() {
                let Some(governor) = &pipeline.governor else { continue };
                let broadcaster = pipeline.hub.broadcaster.read();
                let Some(broadcaster) = broadcaster.as_ref() else { continue };
                let samples = broadcaster.queue_samples();
                let current = pipeline.encoder.bitrate_kbps();
                if let Some(kbps) = governor.lock().step(&samples, current, now)
                    && pipeline.encoder.set_bitrate(kbps)
                {
                    log::info!("Bitrate dinámico: {current} → {kbps} kbps ({}×{})", pipeline.info.width, pipeline.info.height);
                }
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("butake-live-bitrate".into()).spawn(run) {
        log::error!("No se pudo arrancar el hilo del bitrate: {e}");
    }
}

/// Hilo del compositor: compone los lienzos a la vista a los fps del vídeo
/// (30 como mucho con el preview ahorrador) y deja el preview para la interfaz.
/// Sin ventana visible no compone. Acaba al soltar el motor o en `shutdown`.
fn spawn_compositor(weak: std::sync::Weak<Inner>) {
    let run = move || {
        platform::process::register_media_thread("Playback");
        let mut compositors: [Option<Compositor>; 2] = [None, None];
        let mut seq = 0u64;
        // Ciclos compuestos (para las lecturas sin espera) y ritmo: cada
        // fotograma cae en su tick de la rejilla de `fps`, sin acumular retraso.
        let mut cycle = 0u64;
        // Lecturas del preview por lienzo, de uno en uno: el anillo de lectura
        // se vacía si los ciclos no son seguidos, y con el modo ahorro el preview
        // no se lee en todos los ticks (con el `cycle` global nunca llegaría a leerse).
        let mut preview_cycle = [0u64; 2];
        // Último intento fallido de crear el compositor de cada lienzo: si uno
        // falla y el otro no, no se reintenta (ni se registra) en cada tick.
        let mut compositor_failed: [Option<Instant>; 2] = [None, None];
        let mut next = Instant::now();
        let mut previous_tick: Option<(u32, u64)> = None;
        // Ciclos que el preview aún se lee tras el último cambio, para que el
        // último fotograma salga de las lecturas en vuelo.
        let mut preview_settle = [0u8; 2];
        let mut last_preview_size = [(0u32, 0u32); 2];
        // NV12 por lienzo, versión (programa, con alerta), tamaño y divisor, reutilizados.
        let mut nv12_out: HashMap<(usize, usize, (u32, u32), u32), Vec<u8>> = HashMap::new();
        // `started` de la sesión que se codificaba en el tick anterior.
        let mut was_encoding = None;
        let (mut fps_window, mut fps_frames) = (Instant::now(), 0u32);
        // Mientras se codifica: sin reposo ni ahorro de energía (y sin apagar la
        // pantalla si se captura, o la captura se quedaría en negro).
        let mut activity: Option<platform::process::Activity> = None;
        let mut last_poke = Instant::now();
        // Si en este ciclo hay un preview nuevo (sólo entonces se repinta la interfaz).
        let mut published;
        loop {
            let Some(inner) = weak.upgrade() else { break };
            if inner.stop.load(Ordering::Relaxed) {
                break;
            }
            let video = inner.video.lock().clone();
            let encoding = inner.encoding.lock().clone();
            let fps = if video.eco_preview && encoding.is_none() { video.fps.min(30) } else { video.fps }.clamp(1, 120);
            let visible = super::sys::now_ns().saturating_sub(inner.preview_seen_ns.load(Ordering::Relaxed)) < PREVIEW_STALE_NS;
            if !visible && last_poke.elapsed() >= PREVIEW_POKE {
                // Nadie pinta el preview: un aviso de vez en cuando; si la ventana
                // vuelve a verse, pintará, marcará `preview_seen` y se reanuda.
                last_poke = Instant::now();
                let _ = inner.preview_tx.try_send(());
            }
            inner.consuming.store(visible || encoding.is_some(), Ordering::Relaxed);
            if !visible && encoding.is_none() {
                drop(inner);
                std::thread::sleep(Duration::from_millis(100));
                next = Instant::now();
                previous_tick = None;
                continue;
            }
            let now = Instant::now();
            if next > now {
                drop(inner);
                std::thread::sleep(next - now);
                continue;
            }
            let (index, started, following) = super::sys::video_ticks(now, fps);
            next = following;
            // Ticks enteros que se pasaron sin componer: el equipo no da abasto.
            if let Some((old_fps, last)) = previous_tick.replace((fps, index))
                && old_fps == fps
                && index > last + 1
                && encoding.is_some()
            {
                inner.frames_lagged.fetch_add(index - last - 1, Ordering::Relaxed);
            }
            cycle += 1;
            fps_frames += 1;
            published = false;
            // Modo ahorro: el preview a 30 fps como mucho también en directo
            // (la emisión y la grabación siguen a todos los fps).
            let eco_step = if video.eco_preview && encoding.is_some() { u64::from(fps.div_ceil(30)) } else { 1 };
            let preview_due = index.is_multiple_of(eco_step);
            let window = now.saturating_duration_since(fps_window);
            if window >= Duration::from_secs(1) {
                let measured = fps_frames as f32 / window.as_secs_f32();
                inner.render_fps.store(measured.to_bits(), Ordering::Relaxed);
                (fps_window, fps_frames) = (now, 0);
            }
            // Al acabar la sesión, o si en un mismo tick empieza otra, lo que
            // quedaba en los anillos de lectura no es de esta sesión.
            let same_session = match (&was_encoding, &encoding) {
                (Some(before), Some(e)) => *before == e.started,
                (None, None) => true,
                _ => false,
            };
            if was_encoding.is_some() && !same_session {
                compositors.iter_mut().flatten().for_each(Compositor::stop_encoding);
                nv12_out.clear();
            }
            was_encoding = encoding.as_ref().map(|e| e.started);
            let mut canvases = if visible { inner.preview_canvases.lock().clone() } else { Vec::new() };
            for target in encoding.iter().flat_map(|e| &e.targets) {
                if !canvases.contains(&target.canvas) {
                    canvases.push(target.canvas);
                }
            }
            let vertical = *inner.vertical.lock();
            let scene = inner.scene.lock().clone();
            let transition = {
                let mut active = inner.active_transition.lock();
                if active.as_ref().is_some_and(|t| t.progress(started) >= 1.0) {
                    *active = None;
                    drop(active);
                    // Ya no hace falta lo que sólo usaba la escena anterior.
                    Engine { inner: inner.clone() }.sync_captures();
                    None
                } else {
                    active.clone()
                }
            };
            let overlays = Overlays {
                chat: inner.chat_highlight.lock().clone(),
                messages: inner.chat_messages.lock().clone(),
                alert: inner.twitch_alert.lock().clone(),
                live: encoding
                    .as_ref()
                    .is_some_and(|e| e.targets.iter().any(|t| t.hub.as_ref().is_some_and(|h| h.broadcaster.read().is_some()))),
            };
            let twitch = inner.twitch_dests.lock().clone();
            let slots: HashMap<CaptureKey, Arc<FrameSlot>> =
                inner.captures.lock().iter().map(|(key, entry)| (key.clone(), entry.slot.clone())).collect();
            let keep_display = encoding.is_some()
                && slots.keys().any(|key| matches!(key, CaptureKey::Display { .. } | CaptureKey::Window(_)));
            if encoding.is_some() != activity.is_some() || activity.as_ref().is_some_and(|a| a.keeps_display() != keep_display) {
                // La nueva antes de soltar la anterior: Windows no ve un hueco.
                let next = encoding.is_some().then(|| platform::process::Activity::begin(keep_display));
                activity = next;
            }
            let preview_sizes = *inner.preview_size.lock();
            let mut sizes: HashMap<u64, (f32, f32)> = HashMap::new();
            let mut chat_rects = [None, None];
            for canvas in canvases {
                let size = match (canvas, vertical) {
                    (Canvas::Main, _) => (video.width, video.height),
                    (Canvas::Vertical, Some(size)) => size,
                    (Canvas::Vertical, None) => continue,
                };
                let slot = &mut compositors[ix(canvas)];
                let retry = compositor_failed[ix(canvas)].is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
                if slot.is_none() && retry {
                    *slot = Compositor::new();
                    compositor_failed[ix(canvas)] = slot.is_none().then(Instant::now);
                    *inner.renderer.lock() = match slot {
                        Some(_) => Renderer::Direct3D {
                            name: platform::d3d::device().map(|d| d.adapter.clone()).unwrap_or_default(),
                        },
                        None => Renderer::Failed,
                    };
                }
                let Some(compositor) = slot else { continue };
                // Controlador de la GPU reiniciado: el dispositivo ya no dibuja.
                // Se avisa (diagnóstico de GPU) en vez de emitir en negro sin más.
                if cycle.is_multiple_of(64)
                    && let Some(reason) = platform::d3d::device().and_then(platform::d3d::Device::removed_reason)
                {
                    let mut renderer = inner.renderer.lock();
                    if *renderer != Renderer::Failed {
                        log::error!("Direct3D 11: dispositivo retirado ({reason})");
                        *renderer = Renderer::Failed;
                    }
                }
                let view = scene.for_canvas(canvas);
                let from_view = transition.as_ref().map(|t| (t.from.for_canvas(canvas), t.progress(started), t.kind));
                let from = from_view.as_ref().map(|(scene, t, kind)| (scene, *t, *kind));
                let mut frame_for = |kind: &SourceKind| CaptureKey::for_source(kind).and_then(|key| slots.get(&key)?.get());
                let Some(Composed { program, alert, fresh }) =
                    compose_canvas(compositor, &view, from, size, &overlays, started, &mut frame_for)
                else {
                    continue;
                };
                sizes.extend(compositor.native_sizes.iter().map(|(k, v)| (*k, *v)));
                chat_rects[ix(canvas)] = compositor.chat_rect;
                if let Some(encoding) = encoding.as_ref().filter(|e| started >= e.started) {
                    // Lo que va sólo a Twitch lleva la alerta (salvo las pruebas).
                    let dests: Vec<bool> = twitch.values().filter(|(c, _)| *c == canvas).map(|(_, t)| *t).collect();
                    // Durante una transición no, como en macOS.
                    let twitch_only = !dests.is_empty() && dests.iter().all(|t| *t) && transition.is_none();
                    let pts_ms = started.saturating_duration_since(encoding.started).as_millis() as u64;
                    let targets: Vec<&Target> = encoding.targets.iter().filter(|t| t.canvas == canvas).collect();
                    // Un GOP sólo empieza en ticks que reciben todas las calidades del lienzo.
                    let align = targets.iter().fold(1u64, |a, t| lcm(a, u64::from(t.divisor.max(1))));
                    let tick = super::video_encoder::FrameTick { index, fps, align };
                    // Cada versión (con o sin alerta, tamaño, divisor) se convierte y
                    // se lee una vez por ciclo; la lectura es la de uno o dos antes, con su pts.
                    let mut read: Vec<((usize, (u32, u32), u32), Option<u64>)> = Vec::new();
                    for target in targets {
                        let divisor = target.divisor.max(1);
                        if !index.is_multiple_of(u64::from(divisor)) {
                            continue;
                        }
                        let live = target.hub.as_ref().is_some_and(|h| h.broadcaster.read().is_some());
                        let to_twitch = if target.twitch { transition.is_none() } else { twitch_only };
                        let alert_image = alert.as_ref().filter(|(_, test)| live && to_twitch && !test).map(|(image, _)| image);
                        let (variant, image) = match alert_image {
                            Some(image) => (1, image),
                            None => (0, &program),
                        };
                        let stream = (variant, target.size, divisor);
                        let out = nv12_out.entry((ix(canvas), variant, target.size, divisor)).or_default();
                        let pts = match read.iter().find(|(s, _)| *s == stream) {
                            Some((_, pts)) => *pts,
                            None => {
                                // Las de menos fps cuentan sus propios ciclos (de uno en uno).
                                let cycle = if divisor > 1 { index / u64::from(divisor) } else { cycle };
                                // La marca lleva el pts y el tick: lo que sale es de uno o
                                // dos ciclos antes, y su keyframe se decide por su tick.
                                let tag = pack_tag(pts_ms, index);
                                let pts = compositor.nv12(image, variant == 1, target.size, divisor, tag, cycle, out);
                                read.push((stream, pts));
                                pts
                            }
                        };
                        if let Some((pts, frame_index)) = pts.map(unpack_tag) {
                            // Un búfer que el codificador ya usó: sin reservar memoria nueva.
                            let mut frame = target.encoder.spare_buffer();
                            frame.clear();
                            frame.extend_from_slice(out);
                            let duration_ms = (1000 * u64::from(divisor) / u64::from(fps)).max(1);
                            let tick = super::video_encoder::FrameTick { index: frame_index, ..tick };
                            target.encoder.encode_nv12_at(frame, pts, duration_ms, target.twitch.then_some(tick));
                        }
                    }
                }
                let i = ix(canvas);
                if fresh || preview_sizes[i] != last_preview_size[i] {
                    preview_settle[i] = 3;
                    last_preview_size[i] = preview_sizes[i];
                }
                // Escena quieta: el preview ya muestra este fotograma. Si no se
                // ve, al volver a verse se lee de nuevo.
                let in_preview = visible && inner.preview_canvases.lock().contains(&canvas);
                if !in_preview {
                    preview_settle[i] = 3;
                } else if preview_settle[i] > 0 && preview_due {
                    preview_settle[i] -= 1;
                    seq += 1;
                    preview_cycle[i] += 1;
                    let shown = alert.as_ref().map_or(&program, |(image, _)| image);
                    let last = preview_settle[i] == 0;
                    if let Some(preview) = compositor.render_preview(shown, preview_sizes[i], seq, preview_cycle[i], last) {
                        inner.previews.lock()[i] = Some(Arc::new(preview));
                        published = true;
                    }
                }
            }
            *inner.native_sizes.lock() = sizes;
            *inner.chat_rects.lock() = chat_rects;
            if published {
                let _ = inner.preview_tx.try_send(());
            }
            drop(inner);
            if compositors.iter().all(Option::is_none) {
                // Sin Direct3D: no reintentar a todo ritmo.
                std::thread::sleep(Duration::from_secs(1));
                next = Instant::now();
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("butake-live-compositor".into()).spawn(run) {
        log::error!("No se pudo arrancar el compositor: {e}");
    }
}

/// Una captura de vídeo abierta para una o varias fuentes.
struct CaptureEntry {
    slot: Arc<FrameSlot>,
    /// La sesión se abre en otro hilo (una cámara puede tardar segundos):
    /// mientras tanto, o si falló, queda en `None`.
    session: Arc<Mutex<Option<VideoSession>>>,
    opening: Arc<std::sync::atomic::AtomicBool>,
    last_attempt: Instant,
    /// Sólo en vídeos: silencio y bucle, que se ajustan sin reiniciar.
    video: Option<Arc<VideoControl>>,
    /// Cámaras: desde cuándo nadie usa la imagen, si se detuvo por eso, y el
    /// último fotograma visto (para notar que se ha colgado).
    idle_since: Option<Instant>,
    parked: bool,
    last_frame: (u64, Instant),
}

/// Entre dos intentos de reabrir una captura que falló.
const CAPTURE_RETRY: Duration = Duration::from_secs(3);
/// Tiempo seguido sin nadie que use la imagen (ventana oculta, sin emitir ni
/// grabar) tras el que se detiene una cámara: se apaga su piloto. Al volver a
/// usarse se reanuda sola.
const CAMERA_IDLE_STOP: Duration = Duration::from_secs(30);
/// Una cámara abierta que no entrega imagen en este tiempo se da por colgada.
const CAMERA_STALLED: Duration = Duration::from_secs(3);

impl CaptureEntry {
    fn open(key: CaptureKey, want: (u32, u32), mixer: &Mixer, consuming: &Arc<std::sync::atomic::AtomicBool>) -> Self {
        let video = matches!(key, CaptureKey::Video(_)).then(|| {
            let control = Arc::new(VideoControl::new(consuming.clone()));
            mixer.add_input(&control.audio);
            control
        });
        let entry = Self {
            slot: Arc::new(FrameSlot::default()),
            session: Arc::new(Mutex::new(None)),
            opening: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_attempt: Instant::now(),
            video,
            idle_since: None,
            parked: false,
            last_frame: (0, Instant::now()),
        };
        entry.start(key, want);
        entry
    }

    /// `want`: alto y fps del lienzo.
    fn start(&self, key: CaptureKey, want: (u32, u32)) {
        if self.opening.swap(true, Ordering::AcqRel) {
            return;
        }
        let (slot, session, opening) = (self.slot.clone(), self.session.clone(), self.opening.clone());
        let control = self.video.clone();
        platform::process::spawn_detached("butake-live-open-capture", move || {
            let opened = VideoSession::start(&key, slot, want, control);
            // Si la fuente se quitó mientras tanto, nadie más tiene `session` y
            // la captura se cierra al salir de aquí.
            let previous = std::mem::replace(&mut *session.lock(), opened);
            opening.store(false, Ordering::Release);
            drop(previous);
        });
    }

    /// Sin sesión (o con una que falló) y sin otro intento en curso.
    /// Cámara: la detiene tras un rato sin uso, la reanuda al volver a usarse
    /// y la reabre si se cuelga. `true` si ya se ocupó de ella.
    fn camera_idle(&mut self, key: &CaptureKey, consuming: bool, now: Instant, want: (u32, u32)) -> bool {
        if !consuming {
            let since = *self.idle_since.get_or_insert(now);
            if !self.parked && now.duration_since(since) >= CAMERA_IDLE_STOP && !self.opening.load(Ordering::Acquire) {
                log::info!("Cámara sin uso: se detiene hasta que vuelva a verse ({key:?})");
                self.parked = true;
                if let Some(session) = self.session.lock().take() {
                    platform::process::spawn_detached("butake-live-close-capture", move || drop(session));
                }
            }
            return self.parked;
        }
        self.idle_since = None;
        if std::mem::take(&mut self.parked) {
            self.last_attempt = now;
            self.last_frame = (self.slot.generation(), now);
            self.start(key.clone(), want);
            return true;
        }
        // Abierta pero sin imagen nueva desde hace un rato: colgada (otra app
        // la tomó, el controlador se atascó). Se reabre.
        let generation = self.slot.generation();
        // Abriéndose (puede tardar segundos): el plazo cuenta desde que abre.
        if self.opening.load(Ordering::Acquire) {
            self.last_frame = (generation, now);
            return false;
        }
        if generation != self.last_frame.0 {
            self.last_frame = (generation, now);
        } else if now.duration_since(self.last_frame.1) >= CAMERA_STALLED
            && !self.opening.load(Ordering::Acquire)
            && self.session.lock().as_ref().is_some_and(|s| !s.has_failed())
        {
            log::warn!("La cámara no entrega imagen desde hace {} s: se reabre", CAMERA_STALLED.as_secs());
            self.last_frame = (generation, now);
            self.last_attempt = now;
            if let Some(session) = self.session.lock().take() {
                platform::process::spawn_detached("butake-live-close-capture", move || drop(session));
            }
            self.start(key.clone(), want);
            return true;
        }
        false
    }

    fn needs_reopen(&self) -> bool {
        !self.opening.load(Ordering::Acquire) && self.session.lock().as_ref().is_none_or(VideoSession::has_failed)
    }
}

/// Capturas que conviene tener abiertas en directo aunque no se vean: las que
/// tardan en dar su primera imagen (pantallas, ventanas y cámaras). Los vídeos
/// y las páginas no: sonarían o gastarían sin verse.
fn standby_captures(scenes: &[Scene], vertical: bool) -> Vec<CaptureKey> {
    let mut keys: Vec<CaptureKey> = Vec::new();
    for source in scenes.iter().flat_map(|s| &s.sources).filter(|s| shown(s, vertical)) {
        if let Some(key) = CaptureKey::for_source(&source.kind)
            .filter(|k| !matches!(k, CaptureKey::Video(_) | CaptureKey::Browser(_)) && !keys.contains(k))
        {
            keys.push(key);
        }
    }
    keys
}

impl Inner {
    /// Alto y fps del lienzo principal, para lo que piden las capturas.
    fn capture_want(&self) -> (u32, u32) {
        let video = self.video.lock();
        (video.height.min(video.width), video.fps.max(1))
    }
}

fn shown(source: &crate::config::Source, vertical: bool) -> bool {
    source.visible || (vertical && source.layout(Canvas::Vertical).visible)
}

#[derive(Default)]
struct AudioSessions {
    /// Micrófono pedido (`None`: el predeterminado) y su captura.
    mic: Option<(Option<String>, Arc<AudioSession>)>,
    system: Option<Arc<AudioSession>>,
    /// Lo que pide la configuración. Abrir un dispositivo puede tardar
    /// segundos: se hace en otro hilo y se instala si aún se quiere.
    wanted_mic: Option<Option<String>>,
    wanted_system: bool,
}

/// Cierra una captura en otro hilo: parar WASAPI puede tardar y no debe
/// bloquear la interfaz.
fn close_later(session: Arc<AudioSession>) {
    platform::process::spawn_detached("butake-live-close-capture", move || drop(session));
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}


impl Engine {
    pub fn new(config: &Config) -> (Self, async_channel::Receiver<()>) {
        // Antes de crear el dispositivo Direct3D (lo crea el primer uso).
        platform::d3d::prefer(&config.video.gpu);
        let (preview_tx, preview_rx) = async_channel::bounded(1);
        // El lienzo vertical, ya al arrancar (si no, su preview sale vacío
        // hasta tocar los ajustes).
        let vertical = config.vertical.enabled.then_some((config.vertical.width, config.vertical.height));
        let inner = Arc::new(Inner {
            scene: Mutex::new(Arc::new(config.active_scene().clone())),
            video: Mutex::new(config.video.clone()),
            vertical: Mutex::new(vertical),
            transition: Mutex::new(config.transition),
            preview_size: Mutex::new([(1280, 720), (720, 1280)]),
            preview_seen_ns: AtomicU64::new(0),
            chat_messages: Mutex::new(Arc::new(Vec::new())),
            chat_highlight: Mutex::new(None),
            twitch_alert: Mutex::new(None),
            mixer: Mixer::start(),
            audio_sessions: Mutex::new(AudioSessions::default()),
            captures: Mutex::new(HashMap::new()),
            preview_tx,
            preview_canvases: Mutex::new(vec![Canvas::Main]),
            previews: Mutex::new([None, None]),
            frames_lagged: AtomicU64::new(0),
            renderer: Mutex::new(Renderer::Pending),
            consuming: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            gpu: Mutex::new(GpuSampler::default()),
            cpu: Mutex::new(CpuSampler::default()),
            render_fps: std::sync::atomic::AtomicU32::new(0),
            stop: std::sync::atomic::AtomicBool::new(false),
            session: Mutex::new(None),
            encoding: Mutex::new(None),
            output_workers: OutputWorkers::default(),
            enhanced: enhanced_session::Shared::default(),
            stream_started: Mutex::new(None),
            record_started: Mutex::new(None),
            record_path: Mutex::new(None),
            record_error: Mutex::new(None),
            active_transition: Mutex::new(None),
            standby: Mutex::new(standby_captures(&config.scenes, vertical.is_some())),
            native_sizes: Mutex::new(HashMap::new()),
            chat_rects: Mutex::new([None, None]),
            twitch_dests: Mutex::new(HashMap::new()),
        });
        spawn_compositor(Arc::downgrade(&inner));
        spawn_bitrate(Arc::downgrade(&inner));
        log::info!("Motor de Windows: Direct3D 11, Media Foundation y WASAPI");
        let engine = Self { inner };
        engine.apply_audio(&config.audio);
        engine.sync_captures();
        (engine, preview_rx)
    }

    pub fn mixer(&self) -> &Arc<Mixer> {
        &self.inner.mixer
    }

    // ----- escena y captura -----

    pub fn set_chat_messages(&self, messages: Vec<crate::config::ChatMessage>) {
        *self.inner.chat_messages.lock() = Arc::new(messages);
    }

    pub fn wants_chat_feed(&self) -> bool {
        let vertical = self.inner.vertical.lock().is_some();
        let wanted = |scene: &Scene| {
            scene.sources.iter().any(|s| matches!(s.kind, SourceKind::ChatFeed(_)) && shown(s, vertical))
        };
        wanted(&self.inner.scene.lock()) || self.inner.active_transition.lock().as_ref().is_some_and(|t| wanted(&t.from))
    }

    pub fn chat_messages(&self) -> Arc<Vec<crate::config::ChatMessage>> {
        self.inner.chat_messages.lock().clone()
    }

    pub fn set_chat_highlight(&self, chat: Option<crate::config::ChatHighlight>) {
        *self.inner.chat_highlight.lock() = chat.map(Arc::new);
    }

    pub fn set_twitch_alert(&self, alert: Option<crate::config::TwitchAlert>) {
        *self.inner.twitch_alert.lock() = alert.map(Arc::new);
    }

    /// Cambia la escena. Si es otra escena (no una edición de la misma), el
    /// cambio se hace con la transición configurada.
    pub fn set_scene(&self, scene: &Scene) {
        let next = Arc::new(scene.clone());
        {
            let mut current = self.inner.scene.lock();
            if current.id != next.id {
                let settings = *self.inner.transition.lock();
                let duration = settings.duration();
                *self.inner.active_transition.lock() = (!duration.is_zero()).then(|| Transition {
                    from: current.clone(),
                    start: Instant::now(),
                    duration,
                    kind: settings.kind,
                });
            }
            *current = next;
        }
        self.sync_captures();
    }

    /// Abre las capturas que pide la escena (y la de origen de una
    /// transición) y cierra las que ya no usa. En directo o grabando también
    /// quedan abiertas las de las demás escenas, para cambiar sin espera.
    fn sync_captures(&self) {
        let scene = self.inner.scene.lock().clone();
        let from = self.inner.active_transition.lock().as_ref().map(|t| t.from.clone());
        let vertical = self.inner.vertical.lock().is_some();
        let want = self.inner.capture_want();
        let mut needed: Vec<CaptureKey> = Vec::new();
        for source in scene.sources.iter().chain(from.iter().flat_map(|s| &s.sources)).filter(|s| shown(s, vertical)) {
            if let Some(key) = CaptureKey::for_source(&source.kind).filter(|k| !needed.contains(k)) {
                needed.push(key);
            }
        }
        if self.is_streaming() || self.is_recording() {
            for key in self.inner.standby.lock().iter() {
                if !needed.contains(key) {
                    needed.push(key.clone());
                }
            }
        }
        let mut captures = self.inner.captures.lock();
        let unused: Vec<CaptureKey> = captures.keys().filter(|key| !needed.contains(key)).cloned().collect();
        let removed: Vec<CaptureEntry> = unused.iter().filter_map(|key| captures.remove(key)).collect();
        if !removed.is_empty() {
            // Cerrar una cámara puede tardar: nunca en el hilo de la interfaz.
            platform::process::spawn_detached("butake-live-close-capture", move || drop(removed));
        }
        for key in needed {
            captures.entry(key.clone()).or_insert_with(|| CaptureEntry::open(key, want, &self.inner.mixer, &self.inner.consuming));
        }
        // Varias fuentes pueden compartir un vídeo: suena si alguna no está
        // silenciada y se repite si alguna lo pide.
        let sources: Vec<&crate::config::Source> =
            scene.sources.iter().chain(from.iter().flat_map(|s| &s.sources)).collect();
        for (key, entry) in captures.iter() {
            let (CaptureKey::Video(path), Some(control)) = (key, &entry.video) else { continue };
            let (mut muted, mut looping) = (true, false);
            for source in &sources {
                if let SourceKind::Video { path: p, looping: l, muted: m } = &source.kind
                    && p == path
                {
                    muted &= *m;
                    looping |= *l;
                }
            }
            control.audio.set_muted(muted);
            control.looping.store(looping, Ordering::Relaxed);
        }
    }

    /// Reabre las capturas que fallaron (ventana cerrada y vuelta a abrir,
    /// cámara reconectada), como mucho cada `CAPTURE_RETRY`.
    fn check_captures(&self) {
        let want = self.inner.capture_want();
        let now = Instant::now();
        let consuming = self.inner.consuming.load(Ordering::Relaxed);
        for (key, entry) in self.inner.captures.lock().iter_mut() {
            // Los vídeos reintentan solos; las páginas se reabren si su proceso muere.
            if matches!(key, CaptureKey::Video(_)) {
                continue;
            }
            if matches!(key, CaptureKey::Camera(_)) && entry.camera_idle(key, consuming, now, want) {
                continue;
            }
            if now.duration_since(entry.last_attempt) >= CAPTURE_RETRY && entry.needs_reopen() {
                entry.last_attempt = now;
                entry.start(key.clone(), want);
            }
        }
    }

    /// Todas las escenas: en directo, sus pantallas, ventanas y cámaras siguen
    /// abiertas (no los vídeos ni las páginas, que se reinician al verse).
    pub fn set_scenes(&self, scenes: &[Scene]) {
        let vertical = self.inner.vertical.lock().is_some();
        *self.inner.standby.lock() = standby_captures(scenes, vertical);
    }

    pub fn set_source_geometry(&self, id: u64, canvas: Canvas, rect: crate::config::Rect, crop: crate::config::Crop) {
        let mut scene = self.inner.scene.lock();
        if let Some(source) = Arc::make_mut(&mut scene).sources.iter_mut().find(|s| s.id == id) {
            source.set_geometry(canvas, rect, crop);
        }
    }

    pub fn set_hide_notifications(&self, on: bool) {
        super::devices::set_hide_notifications(on);
    }

    pub fn set_transition(&self, transition: TransitionSettings) {
        *self.inner.transition.lock() = transition;
    }

    pub fn in_transition(&self) -> bool {
        self.inner.active_transition.lock().is_some()
    }

    /// Cambia resolución y fps. Mientras hay emisión o grabación se mantienen
    /// los del codificador abierto (su tamaño no puede cambiar), como en macOS.
    pub fn set_video(&self, video: &VideoSettings) {
        let live = self.inner.session.lock().is_some() || self.is_streaming() || self.is_recording();
        let mut current = self.inner.video.lock();
        let mut next = video.clone();
        if live {
            next.width = current.width;
            next.height = current.height;
            next.fps = current.fps;
        }
        let restart = (current.fps, current.height.min(current.width)) != (next.fps, next.height.min(next.width));
        *current = next;
        drop(current);
        // Las capturas piden sus fotogramas al ritmo del lienzo: con otros
        // fps se vuelven a abrir.
        if restart {
            let old: Vec<CaptureEntry> = self.inner.captures.lock().drain().map(|(_, v)| v).collect();
            if !old.is_empty() {
                platform::process::spawn_detached("butake-live-close-capture", move || drop(old));
            }
            self.sync_captures();
        }
    }

    /// Activa (con su tamaño) o desactiva el lienzo vertical. Mientras se
    /// emite en vertical no cambia.
    pub fn set_vertical(&self, size: Option<(u32, u32)>) {
        if self.inner.session.lock().as_ref().is_some_and(Session::uses_vertical) {
            return;
        }
        *self.inner.vertical.lock() = size;
        self.sync_captures();
    }

    pub fn set_preview_canvases(&self, canvases: &[Canvas]) {
        *self.inner.preview_canvases.lock() = canvases.to_vec();
    }

    pub fn restart_capture(&self, kind: &SourceKind) {
        if let Some(key) = CaptureKey::for_source(kind) {
            if let Some(removed) = self.inner.captures.lock().remove(&key) {
                platform::process::spawn_detached("butake-live-close-capture", move || drop(removed));
            }
            self.sync_captures();
        }
    }

    /// Volúmenes, silencio y qué se captura. Como en macOS: sólo se reabre
    /// una captura si cambia el dispositivo o se activa o desactiva.
    pub fn apply_audio(&self, audio: &AudioSettings) {
        let mixer = &self.inner.mixer;
        mixer.mic.set_volume(audio.mic_volume);
        mixer.mic.set_muted(audio.mic_muted);
        mixer.mic.set_voice_processing(audio.voice_processing);
        mixer.system.set_volume(audio.system_volume);
        mixer.system.set_muted(audio.system_muted);
        let want_mic = audio.mic_enabled.then(|| audio.mic_device.clone());
        let mut sessions = self.inner.audio_sessions.lock();
        if want_mic != sessions.wanted_mic {
            sessions.wanted_mic = want_mic.clone();
            if let Some((_, old)) = sessions.mic.take() {
                close_later(old);
            }
            mixer.mic.clear();
            if let Some(device) = want_mic {
                let inner = self.inner.clone();
                platform::process::spawn_detached("butake-live-open-mic", move || {
                    let opened = AudioSession::start(AudioSource::Microphone(device.clone()), inner.mixer.mic.clone());
                    let Some(opened) = opened.map(Arc::new) else { return };
                    let mut sessions = inner.audio_sessions.lock();
                    if sessions.wanted_mic.as_ref() == Some(&device) && sessions.mic.is_none() {
                        sessions.mic = Some((device, opened));
                    } else {
                        close_later(opened);
                    }
                });
            }
        }
        if audio.system_enabled != sessions.wanted_system {
            sessions.wanted_system = audio.system_enabled;
            if let Some(old) = sessions.system.take() {
                close_later(old);
            }
            mixer.system.clear();
            if audio.system_enabled {
                let inner = self.inner.clone();
                platform::process::spawn_detached("butake-live-open-system-audio", move || {
                    let opened = AudioSession::start(AudioSource::System, inner.mixer.system.clone());
                    let Some(opened) = opened.map(Arc::new) else { return };
                    let mut sessions = inner.audio_sessions.lock();
                    if sessions.wanted_system && sessions.system.is_none() {
                        sessions.system = Some(opened);
                    } else {
                        close_later(opened);
                    }
                });
            }
        }
    }

    /// Reabre el micrófono o el audio del sistema si se desconectaron o, sin
    /// emitir ni grabar, si cambió el dispositivo predeterminado de Windows.
    pub fn check_audio_devices(&self) {
        self.check_captures();
        let follow_default = !(self.is_streaming() || self.is_recording());
        let mixer = &self.inner.mixer;
        let (mic, system) = {
            let sessions = self.inner.audio_sessions.lock();
            (sessions.mic.clone(), sessions.system.clone())
        };
        if let Some((device, session)) = mic
            && session.needs_restart(follow_default)
        {
            // Se suelta la vieja y se abre la nueva fuera del cerrojo (puede
            // tardar segundos); se instala si nadie cambió el micrófono mientras.
            let current = {
                let mut sessions = self.inner.audio_sessions.lock();
                let current = sessions.mic.as_ref().is_some_and(|(_, cur)| Arc::ptr_eq(cur, &session));
                if current {
                    log::info!("Reabriendo el micrófono ({})", device.as_deref().unwrap_or("predeterminado del sistema"));
                    if let Some((_, old)) = sessions.mic.take() {
                        close_later(old);
                    }
                    mixer.mic.clear();
                }
                current
            };
            if current && let Some(fresh) = AudioSession::start(AudioSource::Microphone(device.clone()), mixer.mic.clone()) {
                let fresh = Arc::new(fresh);
                let mut sessions = self.inner.audio_sessions.lock();
                if sessions.wanted_mic.as_ref() == Some(&device) && sessions.mic.is_none() {
                    sessions.mic = Some((device, fresh));
                } else {
                    close_later(fresh);
                }
            }
        }
        if let Some(session) = system
            && session.needs_restart(follow_default)
        {
            let current = {
                let mut sessions = self.inner.audio_sessions.lock();
                let current = sessions.system.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session));
                if current {
                    log::info!("Reabriendo el audio del sistema");
                    if let Some(old) = sessions.system.take() {
                        close_later(old);
                    }
                    mixer.system.clear();
                }
                current
            };
            if current && let Some(fresh) = AudioSession::start(AudioSource::System, mixer.system.clone()).map(Arc::new) {
                let mut sessions = self.inner.audio_sessions.lock();
                if sessions.wanted_system && sessions.system.is_none() {
                    sessions.system = Some(fresh);
                } else {
                    close_later(fresh);
                }
            }
        }
    }

    pub fn frame_health(&self, scene: &Scene) -> Vec<(u64, FrameHealth)> {
        let vertical = self.inner.vertical.lock().is_some();
        let slots: HashMap<CaptureKey, Arc<FrameSlot>> =
            self.inner.captures.lock().iter().map(|(key, entry)| (key.clone(), entry.slot.clone())).collect();
        scene
            .sources
            .iter()
            .filter(|s| shown(s, vertical))
            .filter_map(|source| {
                let key = CaptureKey::for_source(&source.kind)?;
                let health = match slots.get(&key).and_then(|slot| slot.get()) {
                    None => FrameHealth::Missing,
                    Some(_) if matches!(source.kind, SourceKind::Browser(_)) => FrameHealth::Ok,
                    Some(frame) if super::sys::is_black(&frame) => FrameHealth::Black,
                    Some(_) => FrameHealth::Ok,
                };
                Some((source.id, health))
            })
            .collect()
    }

    /// En Windows el preview llega como imagen en memoria: ver `preview_image`.
    pub fn preview_frame(&self, _canvas: Canvas) -> Option<PixelBuffer> {
        None
    }

    /// Última imagen del preview de `canvas`, para pintarla en la interfaz.
    pub fn preview_image(&self, canvas: Canvas) -> Option<Arc<PreviewImage>> {
        self.inner.previews.lock()[ix(canvas)].clone()
    }

    pub fn set_preview_size(&self, canvas: Canvas, width: u32, height: u32) {
        self.inner.preview_size.lock()[ix(canvas)] = (width.clamp(64, 3840), height.clamp(64, 3840));
    }

    pub fn preview_seen(&self) {
        self.inner.preview_seen_ns.store(super::sys::now_ns(), Ordering::Relaxed);
    }

    pub fn preview_visible(&self) -> bool {
        super::sys::now_ns().saturating_sub(self.inner.preview_seen_ns.load(Ordering::Relaxed)) < PREVIEW_STALE_NS
    }

    pub fn chat_rect(&self, canvas: Canvas) -> Option<(f32, f32, f32, f32)> {
        self.inner.chat_rects.lock()[ix(canvas)]
    }

    /// Tamaño en píxeles de la última imagen de la fuente.
    pub fn native_size(&self, source_id: u64) -> Option<(f32, f32)> {
        if let Some(size) = self.inner.native_sizes.lock().get(&source_id) {
            return Some(*size);
        }
        let key = {
            let scene = self.inner.scene.lock();
            CaptureKey::for_source(&scene.sources.iter().find(|s| s.id == source_id)?.kind)?
        };
        let frame = self.inner.captures.lock().get(&key)?.slot.get()?;
        Some((frame.width() as f32, frame.height() as f32))
    }

    // ----- emisión y grabación -----

    pub fn is_streaming(&self) -> bool {
        self.inner.stream_started.lock().is_some()
    }

    pub fn is_recording(&self) -> bool {
        self.inner.record_started.lock().is_some()
    }

    /// La sesión de codificación (con el audio), creándola si hace falta.
    fn ensure_session<'a>(&self, guard: &'a mut Option<Session>, config: &Config) -> Result<&'a mut Session> {
        if guard.is_none() {
            let audio = Arc::new(AudioFanout::default());
            let sink = audio.clone();
            let started = self.inner.mixer.start_encoding(config.output.audio_bitrate_kbps, Box::new(move |pkt| sink.push(pkt)))?;
            *guard = Some(Session { pipelines: [None, None], recording: None, enhanced: None, audio, started });
        }
        Ok(guard.as_mut().expect("sesión creada"))
    }

    /// Publica para el hilo del compositor qué codificar.
    fn publish_encoding(&self, session: Option<&Session>) {
        *self.inner.encoding.lock() = session.map(|s| {
            let mut targets = Vec::new();
            let plain = |canvas, p: &Pipeline, hub: Option<Arc<Hub>>| Target {
                canvas,
                encoder: p.encoder.clone(),
                hub,
                size: (p.info.width, p.info.height),
                divisor: 1,
                twitch: false,
            };
            for (i, pipeline) in s.pipelines.iter().enumerate() {
                if let Some(p) = pipeline {
                    targets.push(plain(if i == 0 { Canvas::Main } else { Canvas::Vertical }, p, Some(p.hub.clone())));
                }
            }
            if let Some(p) = &s.recording {
                targets.push(plain(Canvas::Main, p, None));
            }
            if let Some(e) = &s.enhanced {
                targets.extend(e.targets());
            }
            Arc::new(Encoding { started: s.started, targets })
        });
    }

    /// Pone `pipeline` en su sitio y devuelve `info` del que queda. Si otro hilo
    /// abrió el mismo a la vez (el fallback de Twitch mientras se pulsa Grabar),
    /// gana el que ya estaba: sustituirlo dejaría su emisor huérfano, enviando audio.
    fn install<R>(
        &self,
        config: &Config,
        pipeline: Pipeline,
        slot: impl FnOnce(&mut Session) -> &mut Option<Pipeline>,
        info: impl FnOnce(&Pipeline) -> R,
    ) -> Result<R> {
        let mut guard = self.inner.session.lock();
        let session = self.ensure_session(&mut guard, config)?;
        let audio = session.audio.clone();
        let slot = slot(session);
        if let Some(existing) = slot.as_ref() {
            log::info!("Ya había un codificador para ese lienzo: se usa ése");
            return Ok(info(existing));
        }
        audio.add(&pipeline.hub);
        let out = info(slot.insert(pipeline));
        self.publish_encoding(Some(session));
        Ok(out)
    }

    fn encoder_config(&self, canvas: Canvas, config: &Config) -> VideoEncoderConfig {
        let video = self.inner.video.lock().clone();
        let (width, height) = match canvas {
            Canvas::Main => (video.width, video.height),
            Canvas::Vertical => (config.vertical.width, config.vertical.height),
        };
        let out = &config.output;
        VideoEncoderConfig {
            width,
            height,
            fps: video.fps,
            bitrate_kbps: config.stream_bitrate(canvas),
            keyframe_sec: out.keyframe_interval_sec,
            kind: out.encoder,
            profile: out.profile,
            rate_control: out.rate_control,
            real_time: true,
            quality: None,
        }
    }

    /// Codificador y reparto de `canvas`, creándolos si hace falta.
    fn ensure_pipeline(&self, canvas: Canvas, config: &Config) -> Result<Arc<Hub>> {
        if let Some(p) = self.inner.session.lock().as_ref().and_then(|s| s.pipelines[ix(canvas)].as_ref()) {
            return Ok(p.hub.clone());
        }
        if canvas == Canvas::Vertical {
            self.set_vertical(Some((config.vertical.width, config.vertical.height)));
        }
        // Abrir el codificador tarda: fuera del cerrojo de la sesión.
        let pipeline = Pipeline::open(
            &self.encoder_config(canvas, config),
            config.output.audio_bitrate_kbps,
            config.output.dynamic_bitrate,
        )?;
        self.install(config, pipeline, |s| &mut s.pipelines[ix(canvas)], |p| p.hub.clone())
    }

    /// El codificador de la grabación: el del directo del lienzo principal, o
    /// uno propio si la calidad de grabación pide otro bitrate.
    fn ensure_recording_pipeline(&self, config: &Config) -> Result<(Arc<Hub>, StreamInfo, KeyframeRequester)> {
        let video = self.inner.video.lock().clone();
        let Some(video_kbps) = config.output.record_quality.bitrate_kbps(video.width, video.height, video.fps) else {
            let hub = self.ensure_pipeline(Canvas::Main, config)?;
            let guard = self.inner.session.lock();
            let pipeline = guard.as_ref().and_then(|s| s.pipelines[0].as_ref());
            let Some(pipeline) = pipeline else { bail!(tr("No hay sesión de codificación", "No encoding session")) };
            return Ok((hub, pipeline.info, pipeline.requester()));
        };
        if let Some(p) = self.inner.session.lock().as_ref().and_then(|s| s.recording.as_ref()) {
            return Ok((p.hub.clone(), p.info, p.requester()));
        }
        let cfg = VideoEncoderConfig {
            bitrate_kbps: video_kbps,
            profile: H264Profile::High,
            rate_control: RateControl::Abr,
            real_time: false,
            quality: config.output.record_quality.vt_quality(),
            kind: config.output.record_codec.encoder_kind(),
            ..self.encoder_config(Canvas::Main, config)
        };
        let pipeline = Pipeline::open(&cfg, config.output.audio_bitrate_kbps, false)?;
        self.install(config, pipeline, |s| &mut s.recording, |p| (p.hub.clone(), p.info, p.requester()))
    }

    /// Suelta los codificadores que ya no emiten ni graban (y la sesión si no queda ninguno).
    fn end_idle_pipelines(&self) {
        let mut guard = self.inner.session.lock();
        let Some(session) = guard.as_mut() else { return };
        for slot in session.pipelines.iter_mut().chain(std::iter::once(&mut session.recording)) {
            if slot.as_ref().is_some_and(|p| p.hub.idle())
                && let Some(pipeline) = slot.take()
            {
                session.audio.remove(&pipeline.hub);
            }
        }
        if session.is_empty() {
            self.inner.mixer.stop_encoding();
            *guard = None;
        }
        self.publish_encoding(guard.as_ref());
    }

    /// Codifica el audio también a la frecuencia que pide cada destino.
    fn ensure_audio_rates(&self, destinations: &[Destination], config: &Config) -> Result<()> {
        for rate in destinations.iter().map(|d| d.platform.audio_rate()).filter(|r| *r != SAMPLE_RATE) {
            let Some(audio) = self.inner.session.lock().as_ref().map(|s| s.audio.clone()) else { return Ok(()) };
            self.inner.mixer.add_rate(rate, config.output.audio_bitrate_kbps, Box::new(move |pkt| audio.push(pkt)))?;
        }
        Ok(())
    }

    fn broadcast_options(&self, canvas: Canvas, config: &Config) -> BroadcastOptions {
        let hevc = self.inner.session.lock().as_ref().and_then(|s| s.pipelines[ix(canvas)].as_ref()).is_some_and(|p| p.info.hevc);
        BroadcastOptions {
            hevc,
            auto_reconnect: config.output.auto_reconnect,
            max_reconnect_attempts: None,
            video_tracks: 1,
        }
    }

    fn requester(&self, canvas: Canvas) -> KeyframeRequester {
        let encoder = self.inner.session.lock().as_ref().and_then(|s| s.pipelines[ix(canvas)].as_ref().map(Pipeline::requester));
        encoder.unwrap_or_else(|| Arc::new(|_, _| {}))
    }

    fn hub(&self, canvas: Canvas) -> Option<Arc<Hub>> {
        self.inner.session.lock().as_ref()?.pipelines[ix(canvas)].as_ref().map(|p| p.hub.clone())
    }

    pub fn start_stream(&self, config: &Config) -> Result<()> {
        if self.is_streaming() {
            return Ok(());
        }
        let destinations: Vec<Destination> =
            config.destinations.iter().filter(|d| d.enabled && d.is_configured()).map(Destination::for_stream).collect();
        if destinations.is_empty() {
            bail!(tr(
                "No hay destinos activos con servidor y clave. Configúralos en Ajustes → Emisión.",
                "No active destinations with a server and stream key. Set them up in Settings → Stream.",
            ));
        }
        // Twitch con Enhanced Broadcasting va por su cuenta (su servidor lo da Twitch).
        let (enhanced, destinations): (Vec<_>, Vec<_>) = destinations.into_iter().partition(|d| d.uses_enhanced(config));
        for dest in &destinations {
            super::rtmp::parse_url(&dest.server).map_err(|e| anyhow::anyhow!("{}: {e}", dest.name))?;
        }
        let groups: Vec<(Canvas, Vec<Destination>)> = Canvas::ALL
            .into_iter()
            .map(|canvas| (canvas, destinations.iter().filter(|d| config.dest_canvas(d) == canvas).cloned().collect::<Vec<_>>()))
            .filter(|(_, dests)| !dests.is_empty())
            .collect();
        let mut hubs = Vec::with_capacity(groups.len());
        for (canvas, _) in &groups {
            match self.ensure_pipeline(*canvas, config) {
                Ok(hub) => hubs.push(hub),
                Err(e) => {
                    self.end_idle_pipelines();
                    return Err(e);
                }
            }
        }
        if let Err(e) = self.ensure_audio_rates(&destinations, config) {
            self.end_idle_pipelines();
            return Err(e);
        }
        for ((canvas, dests), hub) in groups.iter().zip(hubs) {
            let headers = hub.headers.lock().clone();
            let broadcaster = Broadcaster::start(
                self.inner.output_workers.clone(),
                dests,
                self.broadcast_options(*canvas, config),
                headers,
                self.requester(*canvas),
            );
            *hub.broadcaster.write() = Some(broadcaster);
            hub.sync_headers();
        }
        *self.inner.twitch_dests.lock() =
            destinations.iter().map(|d| (d.id, (config.dest_canvas(d), d.platform == Platform::Twitch))).collect();
        *self.inner.stream_started.lock() = Some(Instant::now());
        if let Some(dest) = enhanced.first() {
            self.start_enhanced(dest, config);
        }
        self.sync_captures();
        let video = self.inner.video.lock().clone();
        let names: Vec<&str> = destinations.iter().chain(&enhanced).map(|d| d.name.as_str()).collect();
        log::info!(
            "Emisión iniciada: {} · {}×{}@{} · {} {} kbps · audio {} kbps",
            names.join(", "), video.width, video.height, video.fps,
            config.output.encoder.label(), config.output.video_bitrate_kbps, config.output.audio_bitrate_kbps,
        );
        Ok(())
    }

    /// Baja el bitrate de un lienzo que ya emite si supera `max` (el de un
    /// destino que se suma en pleno directo).
    fn limit_bitrate(&self, canvas: Canvas, max: u32) {
        let guard = self.inner.session.lock();
        let Some(pipeline) = guard.as_ref().and_then(|s| s.pipelines[ix(canvas)].as_ref()) else { return };
        if let Some(governor) = &pipeline.governor {
            governor.lock().limit(max);
        }
        let current = pipeline.encoder.bitrate_kbps();
        if current > max && pipeline.encoder.set_bitrate(max) {
            log::info!("Bitrate limitado por un destino nuevo: {current} → {max} kbps");
        }
    }

    pub fn add_destination(&self, dest: &Destination, config: &Config) -> Result<()> {
        if !self.is_streaming() {
            return Ok(());
        }
        if !dest.is_configured() {
            bail!("{}", crate::trf!("{}: falta el servidor o la clave", "{}: missing server or stream key", dest.name));
        }
        if dest.uses_enhanced(config) {
            self.start_enhanced(&dest.for_stream(), config);
            return Ok(());
        }
        self.add_regular_destination(dest, config)
    }

    /// Como [`Self::add_destination`], sin Enhanced Broadcasting.
    fn add_regular_destination(&self, dest: &Destination, config: &Config) -> Result<()> {
        // La emisión pudo pararse mientras Twitch respondía (el fallback de Enhanced).
        if !self.is_streaming() {
            return Ok(());
        }
        let dest = dest.for_stream();
        super::rtmp::parse_url(&dest.server).map_err(|e| anyhow::anyhow!("{}: {e}", dest.name))?;
        let canvas = config.dest_canvas(&dest);
        let hub = self.ensure_pipeline(canvas, config)?;
        self.inner.twitch_dests.lock().insert(dest.id, (canvas, dest.platform == Platform::Twitch));
        if let Err(e) = self.ensure_audio_rates(std::slice::from_ref(&dest), config) {
            // Sin esto, el codificador recién abierto seguiría codificando para nadie.
            self.end_idle_pipelines();
            return Err(e);
        }
        self.limit_bitrate(canvas, dest.platform.max_bitrate_kbps());
        // Antes de `broadcaster.write()`: toman `session.lock()`, y otros hilos
        // (estadísticas, bitrate) toman la sesión y luego el emisor.
        let options = self.broadcast_options(canvas, config);
        let requester = self.requester(canvas);
        let mut broadcaster = hub.broadcaster.write();
        match broadcaster.as_mut() {
            Some(b) => b.add(&dest),
            None => {
                let headers = hub.headers.lock().clone();
                *broadcaster = Some(Broadcaster::start(
                    self.inner.output_workers.clone(),
                    std::slice::from_ref(&dest),
                    options,
                    headers,
                    requester,
                ));
                drop(broadcaster);
                hub.sync_headers();
            }
        }
        Ok(())
    }

    pub fn remove_destination(&self, id: u64) {
        self.inner.twitch_dests.lock().remove(&id);
        if self.remove_enhanced(id) {
            self.end_idle_pipelines();
            return;
        }
        let mut emptied = false;
        for canvas in Canvas::ALL {
            let Some(hub) = self.hub(canvas) else { continue };
            let mut slot = hub.broadcaster.write();
            if let Some(b) = slot.as_mut()
                && b.remove(id)
                && b.is_empty()
            {
                if let Some(b) = slot.take() {
                    b.stop();
                }
                emptied = true;
            }
        }
        if emptied {
            self.end_idle_pipelines();
        }
    }

    pub fn resync_stream(&self) -> bool {
        let guard = self.inner.session.lock();
        let Some(session) = guard.as_ref() else { return false };
        let now = Instant::now();
        let cutoff = now.saturating_duration_since(session.started).as_millis() as u32;
        let mut requested = false;
        for hub in session.pipelines.iter().flatten().map(|p| &p.hub).chain(session.enhanced.iter().map(|e| &e.hub)) {
            if let Some(b) = hub.broadcaster.read().as_ref() {
                requested |= b.resync(cutoff);
            }
        }
        if requested {
            self.inner.mixer.resync(now);
        }
        requested
    }

    pub fn stop_stream(&self) {
        {
            let _install = self.inner.enhanced.installing.lock();
            self.inner.enhanced.reset();
            if let Some(session) = self.inner.session.lock().as_mut() {
                session.stop_enhanced();
            }
        }
        for canvas in Canvas::ALL {
            if let Some(hub) = self.hub(canvas)
                && let Some(b) = hub.broadcaster.write().take()
            {
                b.stop();
            }
        }
        if let Some(started) = self.inner.stream_started.lock().take() {
            log::info!("Emisión detenida tras {} s", started.elapsed().as_secs());
        }
        self.inner.twitch_dests.lock().clear();
        self.end_idle_pipelines();
        self.sync_captures();
    }

    /// Graba el lienzo principal en MP4.
    pub fn start_record(&self, config: &Config) -> Result<PathBuf> {
        if let Some(path) = self.inner.record_path.lock().clone().filter(|_| self.is_recording()) {
            return Ok(path);
        }
        let (hub, info, requester) = self.ensure_recording_pipeline(config)?;
        let headers = hub.headers.lock().clone();
        match Recorder::start(&config.output.record_dir, info, headers, requester.clone(), &self.inner.output_workers) {
            Ok(recorder) => {
                let path = recorder.path.clone();
                *self.inner.record_error.lock() = Some(recorder.error.clone());
                *hub.recorder.write() = Some(recorder);
                hub.sync_headers();
                requester(None, KeyframeNeed::Now);
                *self.inner.record_started.lock() = Some(Instant::now());
                *self.inner.record_path.lock() = Some(path.clone());
                log::info!("Grabación iniciada: {}", path.display());
                self.sync_captures();
                Ok(path)
            }
            Err(e) => {
                self.end_idle_pipelines();
                Err(e)
            }
        }
    }

    pub fn stop_record(&self) -> Option<PathBuf> {
        // Codificador propio de la grabación: se deja de alimentar y se vacía
        // antes de cerrar el MP4, para no perder sus últimos fotogramas.
        let own = {
            let mut guard = self.inner.session.lock();
            let own = guard.as_mut().and_then(|s| s.recording.take());
            if let (Some(session), Some(pipeline)) = (guard.as_ref(), own.as_ref()) {
                session.audio.remove(&pipeline.hub);
            }
            self.publish_encoding(guard.as_ref());
            own
        };
        let mut path = None;
        // El vaciado puede tardar unos segundos: en otro hilo, para no frenar
        // la interfaz. Después se suelta el grabador, que cierra el MP4.
        if let Some(pipeline) = own {
            path = pipeline.hub.recorder.read().as_ref().map(|r| r.path.clone());
            std::thread::Builder::new()
                .name("cierre-grabacion".into())
                .spawn(move || {
                    pipeline.encoder.finish();
                    drop(pipeline.hub.recorder.write().take());
                })
                .ok();
        }
        let hubs: Vec<Arc<Hub>> = self
            .inner
            .session
            .lock()
            .as_ref()
            .map(|s| s.recording.iter().chain(s.pipelines[0].iter()).map(|p| p.hub.clone()).collect::<Vec<_>>())
            .unwrap_or_default();
        for hub in hubs {
            if let Some(r) = hub.recorder.write().take() {
                // Al soltarlo se cierra su canal: el hilo drena la cola y cierra el MP4.
                path = Some(r.path);
            }
        }
        *self.inner.record_started.lock() = None;
        self.end_idle_pipelines();
        self.sync_captures();
        path
    }

    pub fn levels(&self) -> Levels {
        let mixer = &self.inner.mixer;
        Levels {
            mic: mixer.mic.take_peak(),
            system: mixer.system.take_peak(),
            master: mixer.take_master_peak(),
            mic_live: mixer.mic.is_live(),
            system_live: mixer.system.is_live(),
            mic_clipping: mixer.mic.clipping(),
        }
    }

    pub fn stats(&self) -> Stats {
        let stream_started = *self.inner.stream_started.lock();
        let record_started = *self.inner.record_started.lock();
        let mut stats = Stats {
            streaming: stream_started.is_some(),
            recording: record_started.is_some(),
            stream_secs: stream_started.map_or(0, |t| t.elapsed().as_secs()),
            record_secs: record_started.map_or(0, |t| t.elapsed().as_secs()),
            render_fps: f32::from_bits(self.inner.render_fps.load(Ordering::Relaxed)),
            frames_lagged: self.inner.frames_lagged.load(Ordering::Relaxed),
            ..Stats::default()
        };
        let session = self.inner.session.lock();
        self.enhanced_stats(session.as_ref(), &mut stats);
        if let Some(session) = session.as_ref() {
            for (i, slot) in session.pipelines.iter().enumerate() {
                let Some(pipeline) = slot else { continue };
                let canvas = if i == 0 { Canvas::Main } else { Canvas::Vertical };
                stats.frames_encoded += pipeline.encoder.frames_encoded();
                stats.frames_failed += pipeline.encoder.frames_failed();
                stats.encoders.push(EncoderStatus {
                    canvas,
                    kind: pipeline.kind,
                    hardware: pipeline.encoder.hardware(),
                    detail: Some(pipeline.encoder.name()),
                });
                // El indicador de «bitrate reducido» compara lo actual con lo pedido.
                stats.bitrates.push(CanvasBitrate {
                    canvas,
                    current: pipeline.encoder.bitrate_kbps(),
                    target: pipeline.info.video_kbps,
                });
                if let Some(b) = pipeline.hub.broadcaster.read().as_ref() {
                    add_destinations(&mut stats, b);
                }
                if let Some(r) = pipeline.hub.recorder.read().as_ref() {
                    stats.record_bytes = r.bytes.load(Ordering::Relaxed);
                }
            }
            if let Some(recording) = &session.recording {
                // Con emisión, sus fotogramas ya se contaron (los mismos, a la vez).
                if session.pipelines[0].is_none() {
                    stats.frames_encoded += recording.encoder.frames_encoded();
                    stats.frames_failed += recording.encoder.frames_failed();
                }
                stats.encoders.push(EncoderStatus {
                    canvas: Canvas::Main,
                    kind: recording.kind,
                    hardware: recording.encoder.hardware(),
                    detail: Some(tr("Grabación", "Recording").to_owned()),
                });
                if let Some(r) = recording.hub.recorder.read().as_ref() {
                    stats.record_bytes = r.bytes.load(Ordering::Relaxed);
                }
            }
        }
        drop(session);
        (stats.cpu_percent, stats.mem_mb) = self.inner.cpu.lock().sample();
        let renderer = self.inner.renderer.lock().clone();
        stats.gpu = self.inner.gpu.lock().sample(&renderer);
        stats.record_error = self.inner.record_error.lock().as_ref().and_then(|e| e.lock().clone());
        stats
    }

    pub fn wait_for_outputs(&self) {
        self.inner.output_workers.wait();
    }

    pub fn shutdown(&self) {
        self.stop_stream();
        self.stop_record();
        self.inner.stop.store(true, Ordering::Relaxed);
        // Cerrar una cámara espera a su lectura: en otro hilo, para que salir no se cuelgue.
        let captures = std::mem::take(&mut *self.inner.captures.lock());
        platform::process::spawn_detached("butake-live-close-captures", move || drop(captures));
        let mut sessions = self.inner.audio_sessions.lock();
        sessions.wanted_mic = None;
        sessions.wanted_system = false;
        sessions.mic = None;
        sessions.system = None;
        drop(sessions);
        self.inner.mixer.shutdown();
    }
}

/// Uso de CPU (porcentaje de un núcleo, como en macOS) y memoria del proceso.
#[derive(Default)]
struct CpuSampler {
    last: Option<(Instant, f64)>,
    cpu: f32,
    mem: f32,
}

impl CpuSampler {
    fn sample(&mut self) -> (f32, f32) {
        let now = Instant::now();
        if self.last.is_some_and(|(t, _)| now.saturating_duration_since(t) < Duration::from_millis(900)) {
            return (self.cpu, self.mem);
        }
        let total = platform::process::cpu_time_secs();
        if let Some((t, prev)) = self.last {
            let dt = now.saturating_duration_since(t).as_secs_f64();
            if dt > 0.0 {
                self.cpu = (((total - prev).max(0.0) / dt) * 100.0) as f32;
            }
        }
        self.last = Some((now, total));
        if let Some(bytes) = platform::process::phys_footprint() {
            self.mem = bytes as f32 / 1_048_576.0;
        }
        (self.cpu, self.mem)
    }
}
