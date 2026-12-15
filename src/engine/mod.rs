//! Motor de emisión: captura, composición, codificación y envío.
//!
//! Los módulos comunes (FLV, RTMP, salidas, grabación MP4, mezcla de audio)
//! son iguales en todos los sistemas. Los que tocan GPU, captura y codificador
//! tienen una versión por sistema con la misma API: la de macOS en esta carpeta
//! (Metal, ScreenCaptureKit, VideoToolbox) y la de Windows en `windows/`.

// Comunes.
#[cfg_attr(not(windows), allow(dead_code))]
pub mod annexb;
pub mod audio;
pub mod capture;
pub mod device_list;
pub mod enhanced;
pub mod flv;
pub mod gpu;
pub mod hub;
pub mod keyframe;
pub mod sys;
pub mod output;
pub mod governor;
pub mod overlay;
pub mod recorder;
pub mod rtmp;
pub mod stats;
#[cfg(test)]
pub mod test_rtmp;
pub mod voice;

// macOS.
#[cfg(target_os = "macos")]
pub mod browser;
#[cfg(target_os = "macos")]
pub mod compositor;
#[cfg(target_os = "macos")]
pub mod core;
#[cfg(target_os = "macos")]
pub mod devices;
#[cfg(target_os = "macos")]
pub mod media;
#[cfg(target_os = "macos")]
pub mod segment;
#[cfg(target_os = "macos")]
pub mod video_encoder;

// Windows (esqueleto: ver docs/WINDOWS.md).
#[cfg(windows)]
#[path = "windows/compositor.rs"]
pub mod compositor;
#[cfg(windows)]
#[path = "windows/alerts.rs"]
mod alerts;
#[cfg(windows)]
#[path = "windows/media.rs"]
pub mod media;
#[cfg(windows)]
#[path = "windows/cards.rs"]
mod cards;
#[cfg(windows)]
#[path = "windows/chat_feed.rs"]
mod chat_feed;
#[cfg(windows)]
#[path = "windows/core.rs"]
pub mod core;
#[cfg(windows)]
#[path = "windows/devices.rs"]
pub mod devices;
#[cfg(windows)]
#[path = "windows/video_encoder.rs"]
pub mod video_encoder;

pub use self::core::Engine;
pub use self::stats::{DestStats, FrameHealth, Stats};
pub use self::output::DestState;

#[cfg(target_os = "macos")]
use self::audio::AudioInput;
#[cfg(target_os = "macos")]
use self::capture::{CaptureKey, FrameSlot};
#[cfg(target_os = "macos")]
use crate::config::VideoSettings;
#[cfg(target_os = "macos")]
use std::any::Any;
#[cfg(target_os = "macos")]
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "macos")]
pub(super) fn frame_timings_enabled() -> bool {
    std::env::var_os("BUTAKE_LIVE_FRAME_TIMINGS").is_some_and(|v| v == "1")
}

#[cfg(target_os = "macos")]
/// Arranca la captura de vídeo para `key`. La sesión se detiene al soltar el valor devuelto.
/// `control` sólo se usa con vídeos: su audio y si se repite. `consuming` indica
/// si alguien usa los frames (las páginas web no se capturan si no).
pub fn start_capture(
    key: &CaptureKey,
    slot: Arc<FrameSlot>,
    video: &VideoSettings,
    control: Option<Arc<media::VideoControl>>,
    consuming: &Arc<AtomicBool>,
) -> Arc<dyn Any + Send + Sync> {
    use devices::{AvCapture, ScreenCapture, ScreenTarget};
    match key {
        CaptureKey::Display { display, cursor } => {
            let target = ScreenTarget::Display { display: display.clone(), cursor: *cursor };
            Arc::new(ScreenCapture::start(target, Some(slot), None, video, Some(consuming.clone())))
        }
        CaptureKey::Window(id) => {
            let target = ScreenTarget::Window(*id);
            Arc::new(ScreenCapture::start(target, Some(slot), None, video, Some(consuming.clone())))
        }
        CaptureKey::Camera(device) => {
            Arc::new(AvCapture::camera(device, slot, (video.height.min(video.width), video.fps), consuming.clone()))
        }
        CaptureKey::Video(path) => {
            Arc::new(media::VideoPlayer::start(path, slot, control.unwrap_or_default(), consuming.clone(), video.fps))
        }
        CaptureKey::Browser(source) => Arc::new(browser::BrowserCapture::start(source, slot, consuming.clone())),
    }
}

#[cfg(target_os = "macos")]
pub fn start_mic(device: Option<&str>, input: Arc<AudioInput>) -> Option<Arc<dyn Any + Send + Sync>> {
    Some(Arc::new(devices::AvCapture::microphone(device, input)))
}

#[cfg(target_os = "macos")]
pub fn start_system_audio(input: Arc<AudioInput>) -> Option<Arc<dyn Any + Send + Sync>> {
    let video = VideoSettings::default();
    Some(Arc::new(devices::ScreenCapture::start(devices::ScreenTarget::SystemAudio, None, Some(input), &video, None)))
}
