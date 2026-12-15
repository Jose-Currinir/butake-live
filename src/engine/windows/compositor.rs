//! Compositor en Windows: convierte la escena en rectángulos que dibuja
//! `platform::render` con Direct3D 11 (el equivalente de `engine/compositor.rs`
//! sobre Metal).
//!
//! Estado: pantallas, ventanas, cámaras y colores, con posición, recorte,
//! opacidad, esquinas redondeadas, círculo y borde, y el preview de cada
//! lienzo. Falta (TODO(windows)): imágenes (WIC), textos y cuenta atrás
//! (DirectWrite), chat y alertas, sombras, recorte de fondo y transiciones.

use crate::config::{Countdown, Mask, Scene, SourceKind, contain};
use platform::cv::{BufferPool, Format, PixelBuffer};
use platform::render::{Fill, Quad, Renderer};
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

/// Imagen del preview ya en memoria (BGRA, `width * 4` bytes por fila) para
/// que la interfaz la pinte. `seq` cambia con cada imagen nueva.
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub seq: u64,
}

const FULL_UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Rectángulos de la escena, de atrás adelante. `frame_for` da la última
/// imagen de una fuente con captura.
pub fn quads(scene: &Scene, mut frame_for: impl FnMut(&SourceKind) -> Option<PixelBuffer>) -> Vec<Quad> {
    let mut quads = Vec::with_capacity(scene.sources.len());
    for source in &scene.sources {
        if !source.visible || source.w < 1.0 || source.h < 1.0 || source.opacity <= 0.001 {
            continue;
        }
        let frame = match &source.kind {
            SourceKind::Color { rgb } => {
                quads.push(Quad::plain(Fill::Color(*rgb), [source.x, source.y, source.w, source.h], FULL_UV, source.opacity));
                continue;
            }
            SourceKind::Display { .. }
            | SourceKind::Window { .. }
            | SourceKind::Camera { .. }
            | SourceKind::Video { .. }
            | SourceKind::Browser(_) => frame_for(&source.kind),
            // TODO(windows): imágenes, textos, cuenta atrás, chat y alertas.
            _ => None,
        };
        let Some(frame) = frame else { continue };
        let (iw, ih) = (frame.width() as f32, frame.height() as f32);
        if iw < 1.0 || ih < 1.0 {
            continue;
        }
        // "Contain": la parte visible nunca se deforma dentro de su rectángulo.
        let ((x, y, w, h), _) = contain(source.rect(), source.crop.visible((iw, ih)));
        let effects = &source.effects;
        let radius = match effects.mask {
            Mask::None => 0.0,
            Mask::Rounded => effects.radius.max(0.0),
            Mask::Circle => 1.0e6,
        };
        // El círculo es un círculo centrado en la imagen, no una cápsula.
        let shape = if effects.mask == Mask::Circle { (w.min(h), w.min(h)) } else { (w, h) };
        quads.push(Quad {
            fill: Fill::Image(frame),
            rect: [x, y, w, h],
            uv: source.crop.uv((iw, ih)),
            opacity: source.opacity,
            shape,
            radius,
            border: effects.border_width.clamp(0.0, w.min(h) / 2.0),
            border_rgb: effects.border_rgb,
        });
    }
    quads
}

fn pool_for(pool: &mut Option<BufferPool>, (w, h): (u32, u32)) -> Option<PixelBuffer> {
    if pool.as_ref().is_none_or(|p| p.size() != (w, h)) {
        *pool = Some(BufferPool::new(w, h, Format::Bgra));
    }
    pool.as_ref()?.get()
}

/// Compositor de un lienzo: su imagen de programa y su preview.
pub struct Compositor {
    renderer: Renderer,
    program: Option<BufferPool>,
    preview: Option<BufferPool>,
}

impl Compositor {
    pub fn new() -> Option<Self> {
        match Renderer::new() {
            Ok(renderer) => Some(Self { renderer, program: None, preview: None }),
            Err(e) => {
                log::error!("No se pudo crear el compositor Direct3D 11: {e}");
                None
            }
        }
    }

    /// Compone `scene` en una imagen de `size` (el lienzo).
    pub fn render_program(
        &mut self,
        scene: &Scene,
        size: (u32, u32),
        frame_for: impl FnMut(&SourceKind) -> Option<PixelBuffer>,
    ) -> Option<PixelBuffer> {
        let target = pool_for(&mut self.program, (size.0.max(2), size.1.max(2)))?;
        self.renderer.render(&target, 0x000000, &quads(scene, frame_for));
        Some(target)
    }

    /// `program` en NV12 (BT.709, rango limitado) para el codificador.
    pub fn nv12(&mut self, program: &PixelBuffer, out: &mut Vec<u8>) -> bool {
        self.renderer.to_nv12(program, out)
    }

    /// Escala `program` al tamaño del preview y lo lee a la memoria.
    pub fn render_preview(&mut self, program: &PixelBuffer, size: (u32, u32), seq: u64) -> Option<PreviewImage> {
        let (pw, ph) = (size.0.max(2), size.1.max(2));
        let target = pool_for(&mut self.preview, (pw, ph))?;
        let quad = Quad::plain(Fill::Image(program.clone()), [0.0, 0.0, pw as f32, ph as f32], FULL_UV, 1.0);
        self.renderer.render(&target, 0x000000, &[quad]);
        let mut bgra = Vec::new();
        self.renderer.read(&target, &mut bgra).then_some(PreviewImage { width: pw, height: ph, bgra, seq })
    }
}
