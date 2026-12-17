//! Pantallas (equivalente en Windows a lo que la app usa de `cg.rs`).

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows_sys::core::BOOL;

/// (id, nombre de dispositivo, ancho, alto) de cada pantalla.
fn monitors() -> Vec<(u32, String, u32, u32)> {
    monitors_with_handles().into_iter().map(|(id, name, w, h, _)| (id, name, w, h)).collect()
}

/// Como `monitors`, con el `HMONITOR` de cada una.
fn monitors_with_handles() -> Vec<(u32, String, u32, u32, HMONITOR)> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` es el puntero al Vec que pasa `monitors` y vive durante la enumeración.
        let list = unsafe { &mut *(data as *mut Vec<(u32, String, u32, u32, HMONITOR)>) };
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: monitor válido durante el callback; `info` local con `cbSize` puesto.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } != 0 {
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..len]);
            let id = list.len() as u32 + 1;
            let r = info.monitorInfo.rcMonitor;
            list.push((id, name, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32, monitor));
        }
        1
    }
    let mut list: Vec<(u32, String, u32, u32, HMONITOR)> = Vec::new();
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

/// La pantalla principal (la que Windows marca como tal; si no, la primera).
pub fn main_display() -> u32 {
    use windows_sys::Win32::Graphics::Gdi::MONITORINFO;
    use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    monitors_with_handles()
        .into_iter()
        .find(|(.., monitor)| {
            let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
            info.cbSize = size_of::<MONITORINFO>() as u32;
            // SAFETY: `info` local con `cbSize` puesto.
            unsafe { GetMonitorInfoW(*monitor, &mut info) != 0 && info.dwFlags & MONITORINFOF_PRIMARY != 0 }
        })
        .map_or(1, |(id, ..)| id)
}

/// Nombre del monitor (el de su EDID, p. ej. «DELL U2723QE») por nombre de
/// dispositivo (`\\.\DISPLAY1`). Vacío si Windows no lo da.
pub fn monitor_names() -> std::collections::HashMap<String, String> {
    use windows_sys::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    let text = |s: &[u16]| String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]);
    let mut names = std::collections::HashMap::new();
    let (mut paths_len, mut modes_len) = (0u32, 0u32);
    // SAFETY: salidas locales.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths_len, &mut modes_len) } != 0 {
        return names;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_len as usize];
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![unsafe { std::mem::zeroed() }; modes_len as usize];
    // SAFETY: los arreglos tienen el tamaño que se declara.
    let status = unsafe {
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths_len, paths.as_mut_ptr(), &mut modes_len, modes.as_mut_ptr(),
            std::ptr::null_mut())
    };
    if status != 0 {
        return names;
    }
    for path in &paths[..paths_len as usize] {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        source.header.adapterId = path.sourceInfo.adapterId;
        source.header.id = path.sourceInfo.id;
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        target.header.adapterId = path.targetInfo.adapterId;
        target.header.id = path.targetInfo.id;
        // SAFETY: cada paquete es local y su cabecera declara su tipo y tamaño.
        let ok = unsafe {
            DisplayConfigGetDeviceInfo(&mut source.header) == 0 && DisplayConfigGetDeviceInfo(&mut target.header) == 0
        };
        let friendly = text(&target.monitorFriendlyDeviceName);
        if ok && !friendly.is_empty() {
            names.insert(text(&source.viewGdiDeviceName), friendly);
        }
    }
    names
}

/// `HMONITOR` de la pantalla `id` ahora mismo, para Windows.Graphics.Capture.
pub(crate) fn monitor_handle(id: u32) -> Option<HMONITOR> {
    monitors_with_handles().into_iter().find(|(i, ..)| *i == id).map(|(.., handle)| handle)
}
