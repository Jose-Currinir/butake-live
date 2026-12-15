//! Motor en Windows: misma API que `engine/core.rs` para que la interfaz,
//! las cuentas, el chat y la configuración funcionen igual.
//!
//! Estado: guarda la escena, el chat y los ajustes que le manda la interfaz;
//! captura el micrófono y el audio del sistema (WASAPI) hacia el `Mixer`
//! común; abre las pantallas, ventanas y cámaras de la escena (sus imágenes
//! llegan a un `FrameSlot` por captura, como en macOS), y un hilo compone cada
//! lienzo con Direct3D 11 para el preview mientras la ventana lo pinta.
//! Todavía no codifica vídeo ni emite: `start_stream` y `start_record` fallan
//! con un mensaje claro.
//!
//! Lo que falta, en orden (ver `docs/WINDOWS.md`):
//! 1. Vídeos (Media Foundation) y páginas web (WebView2) como fuentes.
//! 2. Compositor D3D11 (`engine/windows/compositor.rs`) y preview.
//! 3. Codificador Media Foundation (`engine/windows/video_encoder.rs`) y AAC (`platform::aac`).
//! 4. Unir todo con los módulos comunes (`output`, `rtmp`, `recorder`, `enhanced`),
//!    que ya compilan y no cambian.

use super::audio::Mixer;
use super::capture::{CaptureKey, FrameSlot};
use super::compositor::{Compositor, PreviewImage};
use super::devices::{AudioSession, VideoSession};
use super::stats::{FrameHealth, Levels, Stats};
use super::sys::PixelBuffer;
use platform::capture::AudioSource;
use crate::config::{AudioSettings, Canvas, Config, Destination, Scene, SourceKind, TransitionSettings, VideoSettings};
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
    stop: std::sync::atomic::AtomicBool,
}

/// Hilo del compositor: compone los lienzos a la vista a los fps del vídeo
/// (30 como mucho con el preview ahorrador) y deja el preview para la interfaz.
/// Sin ventana visible no compone. Acaba al soltar el motor o en `shutdown`.
fn spawn_compositor(weak: std::sync::Weak<Inner>) {
    let run = move || {
        let mut compositors: [Option<Compositor>; 2] = [None, None];
        let mut seq = 0u64;
        loop {
            let Some(inner) = weak.upgrade() else { break };
            if inner.stop.load(Ordering::Relaxed) {
                break;
            }
            let video = inner.video.lock().clone();
            let fps = if video.eco_preview { video.fps.min(30) } else { video.fps }.clamp(1, 120);
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            let started = Instant::now();
            let visible = super::sys::now_ns().saturating_sub(inner.preview_seen_ns.load(Ordering::Relaxed)) < PREVIEW_STALE_NS;
            if !visible {
                drop(inner);
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let canvases = inner.preview_canvases.lock().clone();
            let vertical = *inner.vertical.lock();
            let scene = inner.scene.lock().clone();
            let slots: HashMap<CaptureKey, Arc<FrameSlot>> =
                inner.captures.lock().iter().map(|(key, entry)| (key.clone(), entry.slot.clone())).collect();
            let preview_sizes = *inner.preview_size.lock();
            for canvas in canvases {
                let size = match (canvas, vertical) {
                    (Canvas::Main, _) => (video.width, video.height),
                    (Canvas::Vertical, Some(size)) => size,
                    (Canvas::Vertical, None) => continue,
                };
                let slot = &mut compositors[ix(canvas)];
                if slot.is_none() {
                    *slot = Compositor::new();
                }
                let Some(compositor) = slot else { continue };
                let view = scene.for_canvas(canvas);
                let frame_for = |kind: &SourceKind| CaptureKey::for_source(kind).and_then(|key| slots.get(&key)?.get());
                let Some(program) = compositor.render_program(&view, size, frame_for) else { continue };
                seq += 1;
                let preview = compositor.render_preview(&program, preview_sizes[ix(canvas)], seq);
                inner.previews.lock()[ix(canvas)] = preview.map(Arc::new);
            }
            let _ = inner.preview_tx.try_send(());
            drop(inner);
            if compositors.iter().all(Option::is_none) {
                // Sin Direct3D: no reintentar a todo ritmo.
                std::thread::sleep(Duration::from_secs(1));
            } else if let Some(rest) = interval.checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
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
}

/// Entre dos intentos de reabrir una captura que falló.
const CAPTURE_RETRY: Duration = Duration::from_secs(3);

impl CaptureEntry {
    fn open(key: CaptureKey, fps: u32) -> Self {
        let entry = Self {
            slot: Arc::new(FrameSlot::default()),
            session: Arc::new(Mutex::new(None)),
            opening: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_attempt: Instant::now(),
        };
        entry.start(key, fps);
        entry
    }

    fn start(&self, key: CaptureKey, fps: u32) {
        if self.opening.swap(true, Ordering::AcqRel) {
            return;
        }
        let (slot, session, opening) = (self.slot.clone(), self.session.clone(), self.opening.clone());
        platform::process::spawn_detached("butake-live-open-capture", move || {
            let opened = VideoSession::start(&key, slot, fps);
            // Si la fuente se quitó mientras tanto, nadie más tiene `session` y
            // la captura se cierra al salir de aquí.
            let previous = std::mem::replace(&mut *session.lock(), opened);
            opening.store(false, Ordering::Release);
            drop(previous);
        });
    }

    /// Sin sesión (o con una que falló) y sin otro intento en curso.
    fn needs_reopen(&self) -> bool {
        !self.opening.load(Ordering::Acquire) && self.session.lock().as_ref().is_none_or(VideoSession::has_failed)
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

fn not_yet() -> anyhow::Error {
    anyhow::anyhow!(tr(
        "Emitir y grabar todavía no están disponibles en Windows: falta el motor de vídeo (ver docs/WINDOWS.md).",
        "Streaming and recording aren't available on Windows yet: the video engine is missing (see docs/WINDOWS.md).",
    ))
}

impl Engine {
    pub fn new(config: &Config) -> (Self, async_channel::Receiver<()>) {
        let (preview_tx, preview_rx) = async_channel::bounded(1);
        let inner = Arc::new(Inner {
            scene: Mutex::new(Arc::new(config.active_scene().clone())),
            video: Mutex::new(config.video.clone()),
            vertical: Mutex::new(None),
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
            stop: std::sync::atomic::AtomicBool::new(false),
        });
        spawn_compositor(Arc::downgrade(&inner));
        log::warn!("Motor de Windows incompleto: captura y preview sí; codificación y emisión todavía no");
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
        self.inner.scene.lock().sources.iter().any(|s| matches!(s.kind, SourceKind::ChatFeed(_)))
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

    pub fn set_scene(&self, scene: &Scene) {
        *self.inner.scene.lock() = Arc::new(scene.clone());
        self.sync_captures();
    }

    /// Abre las capturas que pide la escena y cierra las que ya no usa.
    /// TODO(windows): como en macOS, mantener abiertas en directo las de otras
    /// escenas (`standby`) y las de la escena de origen de una transición.
    fn sync_captures(&self) {
        let scene = self.inner.scene.lock().clone();
        let vertical = self.inner.vertical.lock().is_some();
        let fps = self.inner.video.lock().fps.max(1);
        let mut needed: Vec<CaptureKey> = Vec::new();
        for source in scene.sources.iter().filter(|s| shown(s, vertical)) {
            if let Some(key) = CaptureKey::for_source(&source.kind).filter(|k| !needed.contains(k)) {
                needed.push(key);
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
            captures.entry(key.clone()).or_insert_with(|| CaptureEntry::open(key, fps));
        }
    }

    /// Reabre las capturas que fallaron (ventana cerrada y vuelta a abrir,
    /// cámara reconectada), como mucho cada `CAPTURE_RETRY`.
    fn check_captures(&self) {
        let fps = self.inner.video.lock().fps.max(1);
        let now = Instant::now();
        for (key, entry) in self.inner.captures.lock().iter_mut() {
            if matches!(key, CaptureKey::Video(_) | CaptureKey::Browser(_)) {
                continue;
            }
            if now.duration_since(entry.last_attempt) >= CAPTURE_RETRY && entry.needs_reopen() {
                entry.last_attempt = now;
                entry.start(key.clone(), fps);
            }
        }
    }

    pub fn set_scenes(&self, _scenes: &[Scene]) {}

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
        false
    }

    pub fn set_video(&self, video: &VideoSettings) {
        *self.inner.video.lock() = video.clone();
    }

    pub fn set_vertical(&self, size: Option<(u32, u32)>) {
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
        let mut sessions = self.inner.audio_sessions.lock();
        let want_mic = audio.mic_enabled.then(|| audio.mic_device.clone());
        let have_mic = sessions.mic.as_ref().map(|(device, _)| device.clone());
        if want_mic != have_mic {
            if let Some((_, old)) = sessions.mic.take() {
                close_later(old);
            }
            mixer.mic.clear();
            if let Some(device) = want_mic
                && let Some(session) = AudioSession::start(AudioSource::Microphone(device.clone()), mixer.mic.clone())
            {
                sessions.mic = Some((device, Arc::new(session)));
            }
        }
        if audio.system_enabled != sessions.system.is_some() {
            if let Some(old) = sessions.system.take() {
                close_later(old);
            }
            mixer.system.clear();
            if audio.system_enabled {
                sessions.system = AudioSession::start(AudioSource::System, mixer.system.clone()).map(Arc::new);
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
            let mut sessions = self.inner.audio_sessions.lock();
            if sessions.mic.as_ref().is_some_and(|(_, cur)| Arc::ptr_eq(cur, &session)) {
                log::info!("Reabriendo el micrófono ({})", device.as_deref().unwrap_or("predeterminado del sistema"));
                if let Some((_, old)) = sessions.mic.take() {
                    close_later(old);
                }
                mixer.mic.clear();
                if let Some(fresh) = AudioSession::start(AudioSource::Microphone(device.clone()), mixer.mic.clone()) {
                    sessions.mic = Some((device, Arc::new(fresh)));
                }
            }
        }
        if let Some(session) = system
            && session.needs_restart(follow_default)
        {
            let mut sessions = self.inner.audio_sessions.lock();
            if sessions.system.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session)) {
                log::info!("Reabriendo el audio del sistema");
                if let Some(old) = sessions.system.take() {
                    close_later(old);
                }
                mixer.system.clear();
                sessions.system = AudioSession::start(AudioSource::System, mixer.system.clone()).map(Arc::new);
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

    pub fn chat_rect(&self, _canvas: Canvas) -> Option<(f32, f32, f32, f32)> {
        None
    }

    /// Tamaño en píxeles de la última imagen de la fuente.
    pub fn native_size(&self, source_id: u64) -> Option<(f32, f32)> {
        let key = {
            let scene = self.inner.scene.lock();
            CaptureKey::for_source(&scene.sources.iter().find(|s| s.id == source_id)?.kind)?
        };
        let frame = self.inner.captures.lock().get(&key)?.slot.get()?;
        Some((frame.width() as f32, frame.height() as f32))
    }

    // ----- emisión y grabación -----

    pub fn is_streaming(&self) -> bool {
        false
    }

    pub fn is_recording(&self) -> bool {
        false
    }

    pub fn start_stream(&self, _config: &Config) -> Result<()> {
        Err(not_yet())
    }

    pub fn add_destination(&self, _dest: &Destination, _config: &Config) -> Result<()> {
        Err(not_yet())
    }

    pub fn remove_destination(&self, _id: u64) {}

    pub fn resync_stream(&self) -> bool {
        false
    }

    pub fn stop_stream(&self) {}

    pub fn start_record(&self, _config: &Config) -> Result<PathBuf> {
        bail!(not_yet())
    }

    pub fn stop_record(&self) -> Option<PathBuf> {
        None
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
        Stats {
            cpu_percent: 0.0,
            mem_mb: platform::process::phys_footprint().map_or(0.0, |b| b as f32 / 1_048_576.0),
            ..Stats::default()
        }
    }

    pub fn wait_for_outputs(&self) {}

    pub fn shutdown(&self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        self.inner.captures.lock().clear();
        let mut sessions = self.inner.audio_sessions.lock();
        sessions.mic = None;
        sessions.system = None;
        drop(sessions);
        self.inner.mixer.shutdown();
    }
}
