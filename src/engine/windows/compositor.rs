//! Compositor en Windows.
//!
//! TODO(windows): componer las fuentes en Direct3D 11 (el equivalente de
//! `engine/compositor.rs` sobre Metal): texturas de captura compartidas, un
//! pixel shader por tipo de capa, conversión a NV12 BT.709 para el codificador
//! y textos con DirectWrite. Aquí sólo está lo que la interfaz consulta.

use crate::config::Countdown;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// Medición del tiempo de GPU del compositor (pruebas de rendimiento).
pub(crate) static MEASURE_METAL: AtomicBool = AtomicBool::new(false);
pub(crate) static METAL_NS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCALED_PREVIEWS: AtomicU64 = AtomicU64::new(0);

/// Tamaño en píxeles de una imagen en disco.
/// TODO(windows): leerlo con WIC (`IWICImagingFactory::CreateDecoderFromFilename`).
pub fn image_size(_path: &str) -> Option<(f32, f32)> {
    None
}

/// Tamaño de la caja de una cuenta atrás. TODO(windows): medir con DirectWrite.
pub fn countdown_size(_countdown: &Countdown) -> Option<(f32, f32)> {
    None
}
