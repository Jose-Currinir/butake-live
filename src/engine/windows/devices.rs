//! Pantallas, ventanas, cámaras y micrófonos en Windows.
//!
//! Estado: sólo se enumeran las pantallas. Falta:
//! - TODO(windows): ventanas capturables (`EnumWindows` filtrando las visibles
//!   con título, o `GraphicsCapturePicker`).
//! - TODO(windows): cámaras con Media Foundation (`MFEnumDeviceSources` con
//!   `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID`).
//! - TODO(windows): micrófonos con WASAPI (`IMMDeviceEnumerator::EnumAudioEndpoints(eCapture)`)
//!   y el predeterminado (`GetDefaultAudioEndpoint(eCapture, eConsole)`).

pub use super::device_list::{DeviceInfo, DisplayInfo, ShareableContent};
use std::collections::HashMap;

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

pub fn list_cameras() -> Vec<DeviceInfo> {
    Vec::new()
}

pub fn list_microphones() -> Vec<DeviceInfo> {
    Vec::new()
}

pub fn default_microphone() -> Option<DeviceInfo> {
    None
}

/// En macOS deduce el nombre de un USB desconectado de su uniqueID de CoreAudio.
/// Los ids de WASAPI no llevan el nombre.
pub fn name_from_unique_id(_id: &str) -> Option<String> {
    None
}

/// En macOS oculta los avisos del sistema en las capturas. Windows.Graphics.Capture
/// no captura las notificaciones del sistema por defecto.
pub fn set_hide_notifications(_on: bool) {}
