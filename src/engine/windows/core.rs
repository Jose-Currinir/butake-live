//! Motor en Windows: misma API que `engine/core.rs` para que la interfaz,
//! las cuentas, el chat y la configuración funcionen igual.
//!
//! Estado: esqueleto. Guarda la escena, el chat y los ajustes que le manda la
//! interfaz, y mezcla el audio con el `Mixer` común, pero todavía no captura,
//! no compone, no codifica vídeo y no emite. `start_stream` y `start_record`
//! fallan con un mensaje claro.
//!
//! Lo que falta, en orden (ver `docs/WINDOWS.md`):
//! 1. Captura (`platform::capture`, Windows.Graphics.Capture / Media Foundation / WASAPI).
//! 2. Compositor D3D11 (`engine/windows/compositor.rs`) y preview.
//! 3. Codificador Media Foundation (`engine/windows/video_encoder.rs`) y AAC (`platform::aac`).
//! 4. Unir todo con los módulos comunes (`output`, `rtmp`, `recorder`, `enhanced`),
//!    que ya compilan y no cambian.

use super::audio::Mixer;
use super::stats::{FrameHealth, Levels, Stats};
use super::sys::PixelBuffer;
use crate::config::{AudioSettings, Canvas, Config, Destination, Scene, SourceKind, TransitionSettings, VideoSettings};
use crate::i18n::tr;
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::path::PathBuf;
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
    /// Se conserva para que la interfaz no vea el canal cerrado; el preview
    /// avisará por aquí cuando exista el compositor D3D11.
    _preview_tx: async_channel::Sender<()>,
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
            _preview_tx: preview_tx,
        });
        log::warn!("Motor de Windows en esqueleto: sin captura, composición ni emisión todavía");
        (Self { inner }, preview_rx)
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
    }

    pub fn set_preview_canvases(&self, _canvases: &[Canvas]) {}

    pub fn restart_capture(&self, _kind: &SourceKind) {}

    pub fn apply_audio(&self, _audio: &AudioSettings) {}

    pub fn check_audio_devices(&self) {}

    /// Sin captura, ninguna fuente tiene imagen.
    pub fn frame_health(&self, scene: &Scene) -> Vec<(u64, FrameHealth)> {
        scene
            .sources
            .iter()
            .filter(|s| super::capture::CaptureKey::for_source(&s.kind).is_some())
            .map(|s| (s.id, FrameHealth::Missing))
            .collect()
    }

    pub fn preview_frame(&self, _canvas: Canvas) -> Option<PixelBuffer> {
        None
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

    pub fn native_size(&self, _source_id: u64) -> Option<(f32, f32)> {
        None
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
        Levels::default()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            cpu_percent: 0.0,
            mem_mb: platform::process::phys_footprint().map_or(0.0, |b| b as f32 / 1_048_576.0),
            ..Stats::default()
        }
    }

    pub fn wait_for_outputs(&self) {}

    pub fn shutdown(&self) {}
}
