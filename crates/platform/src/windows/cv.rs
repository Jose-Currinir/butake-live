//! Imágenes de vídeo en la GPU (Windows): el equivalente del `CVPixelBuffer`
//! sobre IOSurface de macOS.
//!
//! Un `PixelBuffer` es una textura Direct3D 11 del dispositivo compartido
//! (`d3d::device`). Captura, compositor y codificador la comparten sin copiarla
//! a la memoria del sistema. Clonarlo sólo cuenta una referencia más.

use super::d3d;
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11RenderTargetView, ID3D11ShaderResourceView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_SAMPLE_DESC};

/// Formato de los píxeles (los dos en orden B, G, R y un cuarto byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// Con alfa (capturas de pantalla y ventana, páginas web).
    Bgra,
    /// Sin alfa: el cuarto byte no significa nada (cámaras).
    Bgrx,
    /// Con alfa premultiplicado (textos, tarjetas e imágenes de archivo).
    Pbgra,
}

impl Format {
    /// Formato de textura de Direct3D.
    pub fn dxgi_format(self) -> DXGI_FORMAT {
        self.dxgi()
    }

    fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Format::Bgra | Format::Pbgra => DXGI_FORMAT_B8G8R8A8_UNORM,
            Format::Bgrx => DXGI_FORMAT_B8G8R8X8_UNORM,
        }
    }
}

struct Inner {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    format: Format,
    /// Vistas para leerla y dibujar en ella, creadas la primera vez que se
    /// piden (crearlas en cada fotograma cuesta una llamada al controlador).
    srv: OnceLock<Option<ID3D11ShaderResourceView>>,
    rtv: OnceLock<Option<ID3D11RenderTargetView>>,
}

// SAFETY: la textura es del dispositivo compartido, creado con protección
// multihilo; las texturas de D3D11 se pueden referenciar desde cualquier hilo.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

#[derive(Clone)]
pub struct PixelBuffer(Arc<Inner>);

/// Dos `PixelBuffer` son iguales si son el mismo búfer (como en macOS).
impl PartialEq for PixelBuffer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PixelBuffer {}

impl std::fmt::Debug for PixelBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PixelBuffer({}×{} {:?})", self.0.width, self.0.height, self.0.format)
    }
}

impl PixelBuffer {
    fn create(width: u32, height: u32, format: Format) -> Option<Self> {
        let device = d3d::device()?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: descripción válida, sin datos iniciales; salida local.
        unsafe { device.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.ok()?;
        Some(Self(Arc::new(Inner { texture: texture?, width, height, format, srv: OnceLock::new(), rtv: OnceLock::new() })))
    }

    /// Imagen nueva con `data` (`width * 4` bytes por fila). Para lo que se
    /// prepara en la CPU (textos, tarjetas, imágenes de archivo).
    pub fn from_pixels(width: u32, height: u32, format: Format, data: &[u8]) -> Option<Self> {
        if width == 0 || height == 0 || data.len() < width as usize * height as usize * 4 {
            return None;
        }
        let image = Self::create(width, height, format)?;
        image.upload(data, width as usize * 4);
        Some(image)
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    pub fn format(&self) -> Format {
        self.0.format
    }

    /// La textura, para el compositor y el codificador.
    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.0.texture
    }

    /// Vista para leerla en un shader (la misma en cada llamada).
    pub fn shader_view(&self) -> Option<&ID3D11ShaderResourceView> {
        self.0
            .srv
            .get_or_init(|| {
                let device = d3d::device()?;
                let mut view = None;
                // SAFETY: textura del dispositivo compartido; salida local.
                unsafe { device.device.CreateShaderResourceView(&self.0.texture, None, Some(&mut view)) }.ok()?;
                view
            })
            .as_ref()
    }

    /// Vista para dibujar en ella (la misma en cada llamada).
    pub fn target_view(&self) -> Option<&ID3D11RenderTargetView> {
        self.0
            .rtv
            .get_or_init(|| {
                let device = d3d::device()?;
                let mut view = None;
                // SAFETY: textura del dispositivo compartido; salida local.
                unsafe { device.device.CreateRenderTargetView(&self.0.texture, None, Some(&mut view)) }.ok()?;
                view
            })
            .as_ref()
    }

    /// Copia en la GPU la región `width`×`height` de arriba a la izquierda de
    /// `source` (del mismo formato) a esta imagen.
    pub(crate) fn copy_from(&self, source: &ID3D11Texture2D) {
        let Some(device) = d3d::device() else { return };
        let region = windows::Win32::Graphics::Direct3D11::D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: self.0.width,
            bottom: self.0.height,
            back: 1,
        };
        // SAFETY: las dos texturas son del mismo dispositivo y formato, y la
        // región cabe en las dos (quien llama lo comprueba).
        unsafe { device.context.CopySubresourceRegion(&self.0.texture, 0, 0, 0, 0, source, 0, Some(&region)) };
    }

    /// Sube píxeles de la memoria: `rows` filas de `width * 4` bytes, cada
    /// una `pitch` bytes después de la anterior.
    pub(crate) fn upload(&self, data: &[u8], pitch: usize) {
        let Some(device) = d3d::device() else { return };
        let needed = pitch * (self.0.height as usize - 1) + self.0.width as usize * 4;
        if data.len() < needed {
            return;
        }
        // SAFETY: `data` tiene al menos `height` filas de `pitch` bytes (comprobado).
        unsafe { device.context.UpdateSubresource(&self.0.texture, 0, None, data.as_ptr().cast(), pitch as u32, 0) };
    }

    /// Lee los píxeles a la memoria (`width * 4` bytes por fila). Es lento: una
    /// copia a una textura de lectura y una espera a la GPU. Sólo para avisos
    /// (imagen negra) y capturas de prueba, nunca por cada frame.
    pub fn read_bgra(&self) -> Option<Vec<u8>> {
        let device = d3d::device()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: textura válida; GetDesc sólo rellena `desc`.
        unsafe { self.0.texture.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let (w, h) = (self.0.width as usize, self.0.height as usize);
        let mut out = vec![0u8; w * h * 4];
        // SAFETY: textura de lectura del mismo tamaño y formato; se lee entre
        // Map y Unmap, fila a fila con el `RowPitch` que da el controlador.
        unsafe {
            let mut staging = None;
            device.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            device.context.CopyResource(&staging, &self.0.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            device.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let src = mapped.pData.cast::<u8>();
            for y in 0..h {
                std::ptr::copy_nonoverlapping(src.add(y * mapped.RowPitch as usize), out.as_mut_ptr().add(y * w * 4), w * 4);
            }
            device.context.Unmap(&staging, 0);
        }
        Some(out)
    }
}

/// Reserva de imágenes de un tamaño y formato: reutiliza las que ya nadie usa
/// (como `CVPixelBufferPool`), así no se crea una textura por frame.
pub struct BufferPool {
    width: u32,
    height: u32,
    format: Format,
    buffers: Mutex<Vec<PixelBuffer>>,
}

/// Imágenes vivas como mucho por reserva. Si el compositor retiene más, se
/// descartan frames de la captura en vez de llenar la memoria de vídeo.
const MAX_BUFFERS: usize = 8;

impl BufferPool {
    pub fn new(width: u32, height: u32, format: Format) -> Self {
        Self { width, height, format, buffers: Mutex::new(Vec::new()) }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Una imagen libre, o `None` si están todas en uso o no hay GPU.
    pub fn get(&self) -> Option<PixelBuffer> {
        let mut buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        // Sólo la reserva la tiene: nadie más puede clonarla, así que está libre.
        if let Some(free) = buffers.iter().find(|b| Arc::strong_count(&b.0) == 1) {
            return Some(free.clone());
        }
        if buffers.len() >= MAX_BUFFERS {
            return None;
        }
        let fresh = PixelBuffer::create(self.width, self.height, self.format)?;
        buffers.push(fresh.clone());
        Some(fresh)
    }
}
