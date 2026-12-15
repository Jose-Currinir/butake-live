//! Archivos de vídeo (Windows).
//!
//! TODO(windows): leer pistas con Media Foundation (`IMFSourceReader`).

/// Tamaño (ancho, alto) y si hay que girarlo 90°.
pub type Geometry = ((f64, f64), bool);

pub struct Asset {
    _path: String,
}

impl Asset {
    pub fn open(path: &str) -> Self {
        Self { _path: path.to_owned() }
    }

    /// Geometría de la primera pista de vídeo. Aún no disponible en Windows.
    pub fn video_size(&self) -> Option<Geometry> {
        None
    }
}
