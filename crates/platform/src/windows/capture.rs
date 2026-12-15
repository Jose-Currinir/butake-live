//! Captura de pantalla, cámara y micrófono en Windows.
//!
//! TODO(windows): pantallas y ventanas con Windows.Graphics.Capture
//! (`GraphicsCaptureItem` + `Direct3D11CaptureFramePool`), cámaras con Media
//! Foundation (`IMFSourceReader`) y micrófonos con WASAPI. Aquí sólo está lo
//! que el código común ya usa.

/// Escala (≤ 1) con la que se captura una pantalla de `pixels` píxeles para
/// un lienzo `canvas`. Igual que en macOS: nunca menos de 4K.
pub fn capture_scale(pixels: (f64, f64), canvas: (f64, f64)) -> f64 {
    let cw = if canvas.0.is_finite() { canvas.0.clamp(3840.0, 16384.0) } else { 3840.0 };
    let ch = if canvas.1.is_finite() { canvas.1.clamp(2160.0, 16384.0) } else { 2160.0 };
    (cw / pixels.0.max(1.0)).min(ch / pixels.1.max(1.0)).min(1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Authorized,
    NotDetermined,
    Denied,
}

/// Windows pide permiso de cámara y micro por app en Configuración; las apps
/// de escritorio no tienen diálogo propio. Se da por concedido y, si no lo
/// está, la captura falla y se avisa.
pub fn permission(_video: bool) -> Permission {
    Permission::Authorized
}

pub fn request_permission(_video: bool, then: impl Fn(bool) + Send + 'static) {
    then(true);
}
