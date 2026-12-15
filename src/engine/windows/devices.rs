//! Pantallas, ventanas, cámaras y micrófonos en Windows.
//!
//! Pantallas y ventanas con Windows.Graphics.Capture, cámaras con Media
//! Foundation, micrófonos y audio del sistema con WASAPI.

pub use super::device_list::{DeviceInfo, DisplayInfo, ShareableContent, WindowInfo};
use super::audio::AudioInput;
use super::capture::{CaptureKey, FrameSlot};
use platform::camera::CameraCapture;
use platform::screen::{ScreenCapture, Target};
use platform::capture::{AudioCapture, AudioSource};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Windows no pide permiso para capturar la pantalla.
pub fn screen_permission() -> bool {
    true
}

pub fn request_screen_permission() -> bool {
    true
}

pub fn list_shareable() -> ShareableContent {
    let displays = platform::cg::active_displays()
        .into_iter()
        .map(|id| {
            let (width, height) = platform::cg::display_size(id).unwrap_or((0, 0));
            DisplayInfo { id, uuid: platform::cg::display_uuid(id), width, height }
        })
        .collect();
    let windows = platform::screen::windows()
        .into_iter()
        .map(|w| WindowInfo { id: w.id, title: w.title, app: w.app, width: w.width, height: w.height })
        .collect();
    ShareableContent { displays, windows }
}

/// Nombre de cada pantalla: el del monitor (EDID) y, si Windows no lo da, el
/// de dispositivo (`DISPLAY1`). Dos monitores iguales llevan su número detrás.
pub fn display_names() -> HashMap<u32, String> {
    let friendly = platform::cg::monitor_names();
    let mut names: Vec<(u32, String, String)> = platform::cg::active_displays()
        .into_iter()
        .map(|id| {
            let device = platform::cg::display_uuid(id);
            let short = device.trim_start_matches(r"\\.\").to_owned();
            (id, friendly.get(&device).cloned().unwrap_or_else(|| short.clone()), short)
        })
        .collect();
    let repeated: Vec<String> = names
        .iter()
        .filter(|(_, name, _)| names.iter().filter(|(_, other, _)| other == name).count() > 1)
        .map(|(_, name, _)| name.clone())
        .collect();
    for (_, name, short) in &mut names {
        if repeated.contains(name) && name != short {
            let number = short.trim_start_matches("DISPLAY");
            *name = format!("{name} ({number})");
        }
    }
    names.into_iter().map(|(id, name, _)| (id, name)).collect()
}

pub fn main_display_id() -> u32 {
    platform::cg::main_display()
}

fn to_info(device: platform::capture::Device) -> DeviceInfo {
    DeviceInfo { id: device.id, name: device.name }
}

pub fn list_cameras() -> Vec<DeviceInfo> {
    platform::camera::cameras().into_iter().map(|c| DeviceInfo { id: c.id, name: c.name }).collect()
}

pub fn list_microphones() -> Vec<DeviceInfo> {
    platform::capture::list_devices(false).into_iter().map(to_info).collect()
}

/// Micrófono predeterminado de Windows (Configuración → Sonido → Entrada).
pub fn default_microphone() -> Option<DeviceInfo> {
    platform::capture::default_device(false).map(to_info)
}

/// Captura de audio que alimenta una entrada del mezclador. Se detiene al soltarla.
pub struct AudioSession(AudioCapture);

impl AudioSession {
    /// Micrófono `device` (`None`: el predeterminado) o audio del sistema.
    pub fn start(source: AudioSource, input: Arc<AudioInput>) -> Option<Self> {
        let what = format!("{source:?}");
        let sink = Box::new(move |samples: &[f32], age: std::time::Duration| {
            let at = Instant::now().checked_sub(age);
            input.push_interleaved(samples, usize::from(platform::capture::CHANNELS), at);
        });
        match AudioCapture::start(source, sink) {
            Ok(capture) => Some(Self(capture)),
            Err(e) => {
                log::warn!("No se pudo abrir la captura de audio {what}: {e}");
                None
            }
        }
    }

    /// Ver `AudioCapture::needs_restart`.
    pub fn needs_restart(&self, follow_default: bool) -> bool {
        self.0.needs_restart(follow_default)
    }
}

/// En macOS deduce el nombre de un USB desconectado de su uniqueID de CoreAudio.
/// Los ids de WASAPI no llevan el nombre.
pub fn name_from_unique_id(_id: &str) -> Option<String> {
    None
}

/// En macOS oculta los avisos del sistema en las capturas. Windows.Graphics.Capture
/// no captura las notificaciones del sistema por defecto.
pub fn set_hide_notifications(_on: bool) {}

/// Captura de vídeo que publica en un `FrameSlot`. Se detiene al soltarla.
pub enum VideoSession {
    Screen(ScreenCapture),
    Camera(CameraCapture),
    Video(super::media::VideoPlayer),
}

impl VideoSession {
    /// Abre la captura de `key` a `fps` como mucho. `None` si no se pudo (la
    /// fuente se queda sin imagen y se reintenta más tarde) o si en Windows
    /// todavía no hay captura para ese tipo de fuente (páginas web).
    /// `control`: el audio y el bucle de un vídeo.
    pub fn start(
        key: &CaptureKey,
        slot: Arc<FrameSlot>,
        fps: u32,
        control: Option<Arc<super::media::VideoControl>>,
    ) -> Option<Self> {
        let screen = |target: Target, cursor: bool| {
            let slot = slot.clone();
            ScreenCapture::start(target, cursor, fps, Box::new(move |frame| slot.publish(frame)))
        };
        let opened = match key {
            CaptureKey::Display { display, cursor } => {
                let ids = platform::cg::active_displays();
                let Some(id) = display.resolve(ids, platform::cg::display_uuid) else {
                    log::warn!("La pantalla {display:?} no está conectada");
                    return None;
                };
                screen(Target::Display(id), *cursor).map(VideoSession::Screen)
            }
            CaptureKey::Window(id) => screen(Target::Window(*id), true).map(VideoSession::Screen),
            CaptureKey::Camera(id) => {
                let slot = slot.clone();
                CameraCapture::start(id, Box::new(move |frame| slot.publish(frame))).map(VideoSession::Camera)
            }
            CaptureKey::Video(path) => {
                return Some(VideoSession::Video(super::media::VideoPlayer::start(path, slot, control.unwrap_or_default())));
            }
            // TODO(windows): páginas web con WebView2.
            CaptureKey::Browser(_) => return None,
        };
        opened.map_err(|e| log::warn!("No se pudo abrir la captura {key:?}: {e}")).ok()
    }

    /// La ventana se cerró, la pantalla o la cámara se desconectó.
    pub fn has_failed(&self) -> bool {
        match self {
            VideoSession::Screen(capture) => capture.is_closed(),
            VideoSession::Camera(capture) => capture.has_failed(),
            // El reproductor reintenta solo.
            VideoSession::Video(_) => false,
        }
    }
}
