//! Pantallas, ventanas, cámaras y micrófonos en Windows.
//!
//! Estado: pantallas, micrófonos y audio del sistema (WASAPI). Falta:
//! - TODO(windows): ventanas capturables (`EnumWindows` filtrando las visibles
//!   con título, o `GraphicsCapturePicker`).
//! - TODO(windows): cámaras con Media Foundation (`MFEnumDeviceSources` con
//!   `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID`).

pub use super::device_list::{DeviceInfo, DisplayInfo, ShareableContent};
use super::audio::AudioInput;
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
    ShareableContent { displays, windows: Vec::new() }
}

/// Nombre de cada pantalla. Por ahora el de dispositivo (`\\.\DISPLAY1`);
/// TODO(windows): el nombre del monitor con `DisplayConfigGetDeviceInfo`.
pub fn display_names() -> HashMap<u32, String> {
    platform::cg::active_displays()
        .into_iter()
        .map(|id| (id, platform::cg::display_uuid(id).trim_start_matches(r"\\.\").to_owned()))
        .collect()
}

pub fn main_display_id() -> u32 {
    platform::cg::main_display()
}

fn to_info(device: platform::capture::Device) -> DeviceInfo {
    DeviceInfo { id: device.id, name: device.name }
}

pub fn list_cameras() -> Vec<DeviceInfo> {
    platform::capture::list_devices(true).into_iter().map(to_info).collect()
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
