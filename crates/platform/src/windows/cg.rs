//! Pantallas (equivalente en Windows a lo que la app usa de `cg.rs`).

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows_sys::core::BOOL;

/// (id, nombre de dispositivo, ancho, alto) de cada pantalla.
fn monitors() -> Vec<(u32, String, u32, u32)> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` es el puntero al Vec que pasa `monitors` y vive durante la enumeración.
        let list = unsafe { &mut *(data as *mut Vec<(u32, String, u32, u32)>) };
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: monitor válido durante el callback; `info` local con `cbSize` puesto.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } != 0 {
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..len]);
            let id = list.len() as u32 + 1;
            let r = info.monitorInfo.rcMonitor;
            list.push((id, name, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32));
        }
        1
    }
    let mut list: Vec<(u32, String, u32, u32)> = Vec::new();
    // SAFETY: sin DC ni recorte se enumeran todas las pantallas; el callback sólo
    // usa `list`, que sobrevive a la llamada.
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), (&raw mut list) as LPARAM) };
    list
}

/// Pantallas activas. El id es su posición (1, 2…) en el orden de Windows.
pub fn active_displays() -> Vec<u32> {
    monitors().into_iter().map(|(id, ..)| id).collect()
}

/// Identificador estable de una pantalla: su nombre de dispositivo (`\\.\DISPLAY1`).
pub fn display_uuid(id: u32) -> String {
    monitors().into_iter().find(|(i, ..)| *i == id).map(|(_, name, ..)| name).unwrap_or_default()
}

/// Tamaño en píxeles de una pantalla (`None` si ya no está).
pub fn display_size(id: u32) -> Option<(u32, u32)> {
    monitors().into_iter().find(|(i, ..)| *i == id).map(|(_, _, w, h)| (w, h))
}

/// La pantalla principal es siempre la primera que enumera Windows.
pub fn main_display() -> u32 {
    1
}
