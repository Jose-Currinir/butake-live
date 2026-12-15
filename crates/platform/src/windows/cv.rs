//! Imágenes de vídeo en memoria (Windows).
//!
//! En macOS un `PixelBuffer` es un `CVPixelBuffer` respaldado por IOSurface que
//! comparten captura, Metal, VideoToolbox y la interfaz sin copiar. En Windows
//! el equivalente será una textura D3D11 compartida (`ID3D11Texture2D` con
//! `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`). Mientras no existe el compositor
//! D3D11 es una imagen BGRA en memoria, suficiente para el preview.

use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct PixelBuffer {
    width: u32,
    height: u32,
    /// Píxeles BGRA, `width * 4` bytes por fila.
    bgra: Arc<[u8]>,
}

impl PixelBuffer {
    /// `None` si `bgra` no mide `width * height * 4` bytes.
    pub fn from_bgra(width: u32, height: u32, bgra: Arc<[u8]>) -> Option<Self> {
        (bgra.len() == width as usize * height as usize * 4).then_some(Self { width, height, bgra })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bgra(&self) -> &[u8] {
        &self.bgra
    }
}
