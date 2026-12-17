//! Dibujo en la CPU para textos, tarjetas e imágenes en Windows: DirectWrite
//! mide y dibuja el texto, Direct2D pinta sobre un mapa de bits de WIC y WIC
//! decodifica imágenes (PNG, JPEG, GIF, BMP, TIFF, WebP con su códec, HEIC…).
//!
//! Todo sale en BGRA premultiplicado, origen arriba a la izquierda. Las
//! fábricas son por hilo (Direct2D va en modo de un solo hilo): se puede usar
//! desde cualquier hilo, cada uno con las suyas.

use super::capture::com_init;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICBitmapSource, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface};
use windows_numerics::{Matrix3x2, Vector2};

/// Lado máximo de lo que se dibuja o decodifica (como en macOS).
const MAX_SIDE: u32 = 16384;

/// Imagen BGRA premultiplicada, `width * 4` bytes por fila.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Familia de letra. Windows no trae una «redondeada» del sistema: usa la normal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    System,
    Mono,
    Rounded,
    Serif,
}

impl Family {
    fn name(self) -> &'static str {
        match self {
            Family::System | Family::Rounded => "Segoe UI",
            Family::Mono => "Cascadia Mono",
            Family::Serif => "Georgia",
        }
    }

    /// Si la primera no está instalada.
    fn fallback(self) -> &'static str {
        match self {
            Family::Mono => "Consolas",
            Family::Serif => "Times New Roman",
            _ => "Segoe UI",
        }
    }
}

/// Letra para medir y dibujar texto.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub family: Family,
    /// En píxeles.
    pub size: f32,
    /// 100 a 900 (400 normal, 700 negrita).
    pub weight: u16,
    /// Cifras de ancho fijo (cuentas atrás).
    pub tabular: bool,
}

impl Font {
    pub fn system(size: f32, weight: u16) -> Self {
        Self { family: Family::System, size, weight, tabular: false }
    }

    pub fn bold(size: f32) -> Self {
        Self::system(size, 700)
    }
}

struct Factories {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
}

thread_local! {
    static FACTORIES: Option<Factories> = {
        com_init();
        // SAFETY: llamadas de creación sin punteros propios; COM está iniciado en el hilo.
        let made = unsafe {
            (|| -> windows::core::Result<Factories> {
                Ok(Factories {
                    d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                    dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                    wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                })
            })()
        };
        match made {
            Ok(f) => Some(f),
            Err(e) => {
                log::error!("Direct2D/DirectWrite/WIC no disponibles: {e}");
                None
            }
        }
    };
}

fn with<T>(work: impl FnOnce(&Factories) -> Option<T>) -> Option<T> {
    FACTORIES.with(|f| f.as_ref().and_then(work))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Texto ya maquetado en una línea, listo para medir y dibujar.
pub struct TextLayout {
    layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
}

/// Maqueta `text` en una sola línea (los saltos de línea sí parten).
pub fn layout(text: &str, font: &Font) -> Option<TextLayout> {
    if text.is_empty() {
        return None;
    }
    let size = if font.size.is_finite() { font.size.clamp(1.0, 4000.0) } else { 12.0 };
    let utf16 = wide(text);
    with(|f| {
        // SAFETY: cadenas válidas durante la llamada; los objetos COM se cuentan solos.
        unsafe {
            let weight = DWRITE_FONT_WEIGHT(i32::from(font.weight.clamp(100, 950)));
            // CreateTextFormat acepta familias que no existen (usa otra sin
            // avisar): se elige la primera que esté instalada.
            let installed = |name: &str| {
                let mut collection = None;
                if f.dwrite.GetSystemFontCollection(&mut collection, false).is_err() {
                    return true;
                }
                let Some(collection) = collection else { return true };
                let (mut index, mut exists) = (0u32, windows::core::BOOL(0));
                collection.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists).is_ok() && exists.as_bool()
            };
            let family = [font.family.name(), font.family.fallback()]
                .into_iter()
                .find(|name| installed(name))
                .unwrap_or(font.family.fallback());
            let format = [family].into_iter().find_map(|name| {
                f.dwrite
                    .CreateTextFormat(
                        &HSTRING::from(name),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        &HSTRING::from(""),
                    )
                    .ok()
            })?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            let layout = f.dwrite.CreateTextLayout(&utf16, &format, 1.0e6, 1.0e6).ok()?;
            if font.tabular
                && let Ok(typography) = f.dwrite.CreateTypography()
            {
                let feature = DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 };
                if typography.AddFontFeature(feature).is_ok() {
                    let all = DWRITE_TEXT_RANGE { startPosition: 0, length: utf16.len() as u32 };
                    let _ = layout.SetTypography(&typography, all);
                }
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            Some(TextLayout { layout, width: metrics.widthIncludingTrailingWhitespace, height: metrics.height })
        }
    })
}

/// Ancho y alto de `text` en una línea.
pub fn measure(text: &str, font: &Font) -> Option<(f32, f32)> {
    layout(text, font).map(|l| (l.width, l.height))
}

/// Lienzo de dibujo en la CPU.
pub struct Canvas {
    bitmap: IWICBitmap,
    target: ID2D1RenderTarget,
    width: u32,
    height: u32,
}

fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a: alpha.clamp(0.0, 1.0) }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn premultiplied() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }
}

impl Canvas {
    /// Lienzo transparente de `width`×`height`.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        with(|f| {
            // SAFETY: tamaños válidos y propiedades en la pila durante la llamada.
            unsafe {
                let bitmap =
                    f.wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: premultiplied(),
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let target = f.d2d.CreateWicBitmapRenderTarget(&bitmap, &props).ok()?;
                target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                // Sin ClearType: sobre fondo transparente deja bordes de colores.
                target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                target.BeginDraw();
                target.Clear(Some(&color(0, 0.0)));
                Some(Self { bitmap, target, width, height })
            }
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Rectángulo redondeado relleno.
    pub fn fill_rounded(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, rgb: u32, alpha: f32) {
        if w <= 0.0 || h <= 0.0 || alpha <= 0.0 {
            return;
        }
        let radius = radius.clamp(0.0, w.min(h) / 2.0);
        // SAFETY: el pincel vive durante la llamada.
        unsafe {
            let Ok(brush) = self.target.CreateSolidColorBrush(&color(rgb, alpha), None) else { return };
            let shape = D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: radius, radiusY: radius };
            self.target.FillRoundedRectangle(&shape, &brush);
        }
    }

    /// `image` estirada a `w`×`h` en (`x`, `y`), con las esquinas redondeadas.
    pub fn draw_image(&self, image: &Bitmap, x: f32, y: f32, w: f32, h: f32, radius: f32, opacity: f32) {
        if image.width == 0 || image.height == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        // SAFETY: `image.data` tiene `width * height * 4` bytes y vive durante la llamada.
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: premultiplied(), dpiX: 96.0, dpiY: 96.0 };
            let size = D2D_SIZE_U { width: image.width, height: image.height };
            let Ok(bitmap) =
                self.target.CreateBitmap(size, Some(image.data.as_ptr().cast()), image.width * 4, &props)
            else {
                return;
            };
            let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            let Ok(brush) = self.target.CreateBitmapBrush(&bitmap, Some(&brush_props), None) else { return };
            let (sx, sy) = (w / image.width as f32, h / image.height as f32);
            brush.SetTransform(&Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: x, M32: y });
            brush.SetOpacity(opacity.clamp(0.0, 1.0));
            let radius = radius.clamp(0.0, w.min(h) / 2.0);
            let shape = D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: radius, radiusY: radius };
            self.target.FillRoundedRectangle(&shape, &brush);
        }
    }

    /// Texto maquetado con la esquina superior izquierda de su caja en (`x`, `y`).
    /// Los emojis salen en color.
    pub fn draw_text(&self, text: &TextLayout, x: f32, y: f32, rgb: u32, alpha: f32) {
        // SAFETY: el pincel y la maqueta viven durante la llamada.
        unsafe {
            let Ok(brush) = self.target.CreateSolidColorBrush(&color(rgb, alpha), None) else { return };
            self.target.DrawTextLayout(
                Vector2 { X: x, Y: y },
                &text.layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// Termina de dibujar y devuelve los píxeles.
    pub fn finish(self) -> Option<Bitmap> {
        // SAFETY: el búfer tiene el tamaño exacto del mapa de bits.
        unsafe {
            if let Err(e) = self.target.EndDraw(None, None) {
                log::warn!("Direct2D: {e}");
                return None;
            }
            let stride = self.width * 4;
            let mut data = vec![0u8; (stride * self.height) as usize];
            let source: IWICBitmapSource = self.bitmap.cast().ok()?;
            source.CopyPixels(std::ptr::null(), stride, &mut data).ok()?;
            Some(Bitmap { width: self.width, height: self.height, data })
        }
    }
}

fn convert(f: &Factories, frame: &IWICBitmapSource) -> Option<Bitmap> {
    // SAFETY: el búfer tiene el tamaño exacto de la imagen convertida.
    unsafe {
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let converter = f.wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
        let mut data = vec![0u8; (w * h * 4) as usize];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut data).ok()?;
        Some(Bitmap { width: w, height: h, data })
    }
}

/// Decodifica la primera imagen de un archivo.
pub fn decode_file(path: &str) -> Option<Bitmap> {
    if path.is_empty() || !std::path::Path::new(path).is_file() {
        return None;
    }
    with(|f| {
        // SAFETY: la ruta vive durante la llamada.
        unsafe {
            let decoder = f
                .wic
                .CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame: IWICBitmapSource = decoder.GetFrame(0).ok()?.cast().ok()?;
            convert(f, &frame)
        }
    })
}

/// Tamaño de una imagen en disco, sin decodificarla.
pub fn file_size(path: &str) -> Option<(u32, u32)> {
    if path.is_empty() || !std::path::Path::new(path).is_file() {
        return None;
    }
    with(|f| {
        // SAFETY: la ruta vive durante la llamada.
        unsafe {
            let decoder = f
                .wic
                .CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h).ok()?;
            (w > 0 && h > 0).then_some((w, h))
        }
    })
}

/// Decodifica una imagen en memoria (fotos de perfil, emojis).
pub fn decode(bytes: &[u8]) -> Option<Bitmap> {
    if bytes.is_empty() {
        return None;
    }
    with(|f| {
        // SAFETY: `bytes` vive hasta el final: el flujo de WIC lo lee sin copiarlo
        // y todos los objetos que lo usan se sueltan antes de salir.
        unsafe {
            let stream = f.wic.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let decoder = f.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            let frame: IWICBitmapSource = decoder.GetFrame(0).ok()?.cast().ok()?;
            convert(f, &frame)
        }
    })
}
