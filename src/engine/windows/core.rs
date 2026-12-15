//! Motor en Windows: misma API que `engine/core.rs` para que la interfaz,
//! las cuentas, el chat y la configuración funcionen igual.
//!
//! Estado: guarda la escena, el chat y los ajustes que le manda la interfaz, y
//! captura el micrófono y el audio del sistema (WASAPI) hacia el `Mixer`
//! común, con sus vúmetros. Todavía no captura vídeo, no compone, no codifica
//! vídeo y no emite: `start_stream` y `start_record` fallan con un mensaje claro.
//!
//! Lo que falta, en orden (ver `docs/WINDOWS.md`):
//! 1. Captura de vídeo (`platform::capture`, Windows.Graphics.Capture / Media Foundation).
//! 2. Compositor D3D11 (`engine/windows/compositor.rs`) y preview.
//! 3. Codificador Media Foundation (`engine/windows/video_encoder.rs`) y AAC (`platform::aac`).
//! 4. Unir todo con los módulos comunes (`output`, `rtmp`, `recorder`, `enhanced`),
//!    que ya compilan y no cambian.

use super::audio::Mixer;
use super::devices::AudioSession;
use super::stats::{FrameHealth, Levels, Stats};
use super::sys::PixelBuffer;
use platform::capture::AudioSource;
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
    audio_sessions: Mutex<AudioSessions>,
    /// Se conserva para que la interfaz no vea el canal cerrado; el preview
    /// avisará por aquí cuando exista el compositor D3D11.
    _preview_tx: async_channel::Sender<()>,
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
            _preview_tx: preview_tx,
        });
        log::warn!("Motor de Windows incompleto: audio sí; vídeo, composición y emisión todavía no");
        let engine = Self { inner };
        engine.apply_audio(&config.audio);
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
        let mut sessions = self.inner.audio_sessions.lock();
        sessions.mic = None;
        sessions.system = None;
        drop(sessions);
        self.inner.mixer.shutdown();
    }
}
