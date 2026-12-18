//! Pixel buffers: the Windows counterpart of the CoreVideo wrappers. Same
//! method names; a shared buffer is immutable, so reading it needs no real
//! lock. A buffer may live on the GPU (a captured frame); its pixels are then
//! copied to CPU memory the first time someone reads them.

#![allow(non_upper_case_globals)]

use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::d3d::GpuImage;

/// Four-character pixel format codes, with CoreVideo's names and values.
#[allow(non_upper_case_globals)]
pub mod formats {
    /// 'BGRA'.
    pub const kCVPixelFormatType_32BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    /// '420v': NV12, video range.
    pub const kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange: u32 = u32::from_be_bytes(*b"420v");
    /// '420f': NV12, full range.
    pub const kCVPixelFormatType_420YpCbCr8BiPlanarFullRange: u32 = u32::from_be_bytes(*b"420f");
    /// 'L008': one 8-bit channel.
    pub const kCVPixelFormatType_OneComponent8: u32 = u32::from_be_bytes(*b"L008");
}

use formats::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMatrix {
    Bt601,
    Bt709,
}

#[derive(Debug)]
struct PlaneBuf {
    data: Vec<u8>,
    stride: usize,
    width: usize,
    height: usize,
}

// Keep at most one spare allocation per output size. A frame in a queue or
// in the UI cannot return its planes until the final reader releases it.
type Spare = Mutex<Option<Vec<PlaneBuf>>>;

#[derive(Debug)]
struct Inner {
    width: usize,
    height: usize,
    format: u32,
    matrix: ColorMatrix,
    /// CPU pixels; empty until read back when the frame lives on the GPU.
    planes: OnceLock<Vec<PlaneBuf>>,
    gpu: Option<Arc<GpuImage>>,
    recycle: Weak<Spare>,
    readback: Mutex<()>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(pool) = self.recycle.upgrade()
            && let Ok(mut spare) = pool.try_lock()
            && spare.is_none()
        {
            *spare = self.planes.take();
        }
    }
}

impl Inner {
    fn new(width: usize, height: usize, format: u32, matrix: ColorMatrix) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let plane = |stride: usize, w: usize, h: usize| PlaneBuf { data: vec![0; stride * h], stride, width: w, height: h };
        let planes = match format {
            kCVPixelFormatType_32BGRA => vec![plane(width * 4, width, height)],
            kCVPixelFormatType_OneComponent8 => vec![plane(width, width, height)],
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange | kCVPixelFormatType_420YpCbCr8BiPlanarFullRange => {
                let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
                vec![plane(width, width, height), plane(cw * 2, cw, ch)]
            }
            _ => return None,
        };
        Some(Self { width, height, format, matrix, planes: OnceLock::from(planes), gpu: None, recycle: Weak::new(), readback: Mutex::new(()) })
    }

    fn is_planar(&self) -> bool {
        matches!(
            self.format,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange | kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        )
    }

    /// The CPU pixels, read back from the GPU on first use.
    fn planes(&self) -> Option<&[PlaneBuf]> {
        if let Some(planes) = self.planes.get() {
            return Some(planes);
        }
        let image = self.gpu.as_ref()?;
        // Preview and software encoding can request the same GPU frame at
        // once. Serialize only the initial download, and allow failed reads to retry.
        let _guard = self.readback.lock().ok()?;
        if let Some(planes) = self.planes.get() {
            return Some(planes);
        }
        let sizes = [(self.width, self.height), (self.width.div_ceil(2), self.height.div_ceil(2))];
        let planes = image
            .read()?
            .into_iter()
            .zip(sizes)
            .map(|((data, stride), (width, height))| PlaneBuf { data, stride, width, height })
            .collect();
        Some(self.planes.get_or_init(|| planes))
    }
}

/// A frame that can be shared between threads; cloning it is cheap.
#[derive(Clone, Debug)]
pub struct PixelBuffer(Arc<Inner>);

impl PartialEq for PixelBuffer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PixelBuffer {}

impl PixelBuffer {
    pub fn width(&self) -> usize {
        self.0.width
    }

    pub fn height(&self) -> usize {
        self.0.height
    }

    pub fn pixel_format(&self) -> u32 {
        self.0.format
    }

    pub fn is_planar(&self) -> bool {
        self.0.is_planar()
    }

    pub fn is_bt601(&self) -> bool {
        self.0.matrix == ColorMatrix::Bt601
    }

    /// Frames are always tagged sRGB / BT.709 primaries here.
    pub fn is_p3(&self) -> bool {
        false
    }

    /// `None` when a GPU frame can't be read back.
    pub fn lock_read(&self) -> Option<ReadLock<'_>> {
        Some(ReadLock { planes: self.0.planes()? })
    }

    /// A BGRA frame kept in a GPU texture.
    pub(crate) fn from_gpu(image: Arc<GpuImage>) -> Self {
        let (width, height) = image.size();
        PixelBuffer(Arc::new(Inner {
            width: width as usize,
            height: height as usize,
            format: kCVPixelFormatType_32BGRA,
            matrix: ColorMatrix::Bt709,
            planes: OnceLock::new(),
            gpu: Some(image),
            recycle: Weak::new(),
            readback: Mutex::new(()),
        }))
    }

    /// An NV12 frame kept in a GPU texture.
    pub(crate) fn from_gpu_nv12(image: Arc<GpuImage>, video_range: bool, matrix: ColorMatrix) -> Self {
        let (width, height) = image.size();
        let format = if video_range {
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        } else {
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        };
        PixelBuffer(Arc::new(Inner {
            width: width as usize,
            height: height as usize,
            format,
            matrix,
            planes: OnceLock::new(),
            gpu: Some(image),
            recycle: Weak::new(),
            readback: Mutex::new(()),
        }))
    }

    /// The GPU texture holding this frame, if it has one.
    pub fn gpu_image(&self) -> Option<&Arc<GpuImage>> {
        self.0.gpu.as_ref()
    }

    /// Whether the pixels are in CPU memory already.
    pub fn has_cpu_copy(&self) -> bool {
        self.0.planes.get().is_some()
    }
}

pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Plane<'_> {
    /// Up to `len` bytes of row `y`, clamped to the plane.
    pub fn row(&self, y: usize, len: usize) -> &[u8] {
        let start = y.saturating_mul(self.stride).min(self.data.len());
        let end = start.saturating_add(len.min(self.stride)).min(self.data.len());
        &self.data[start..end]
    }
}

pub struct PlaneMut<'a> {
    pub data: &'a mut [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

pub struct ReadLock<'a> {
    planes: &'a [PlaneBuf],
}

impl ReadLock<'_> {
    pub fn plane(&self, index: usize) -> Option<Plane<'_>> {
        let p = self.planes.get(index)?;
        Some(Plane { data: &p.data, stride: p.stride, width: p.width, height: p.height })
    }
}

/// A frame being written; `into_shared` freezes it.
#[derive(Debug)]
pub struct PixelBufferMut(Inner);

impl PixelBufferMut {
    pub fn new(width: u32, height: u32, pixel_format: u32, matrix: ColorMatrix) -> Option<Self> {
        Inner::new(width as usize, height as usize, pixel_format, matrix).map(Self)
    }

    pub fn width(&self) -> usize {
        self.0.width
    }

    pub fn height(&self) -> usize {
        self.0.height
    }

    pub fn lock(&mut self) -> Option<WriteLock<'_>> {
        Some(WriteLock { buf: &mut self.0 })
    }

    pub fn into_shared(self) -> PixelBuffer {
        PixelBuffer(Arc::new(self.0))
    }
}

pub struct WriteLock<'a> {
    buf: &'a mut Inner,
}

impl WriteLock<'_> {
    pub fn plane_mut(&mut self, index: usize) -> Option<PlaneMut<'_>> {
        let p = self.buf.planes.get_mut()?.get_mut(index)?;
        Some(PlaneMut { data: &mut p.data, stride: p.stride, width: p.width, height: p.height })
    }
}

/// Hands out frames of one size and format.
pub struct BufferPool {
    pub width: u32,
    pub height: u32,
    pixel_format: u32,
    matrix: ColorMatrix,
    spare: Arc<Spare>,
}

impl BufferPool {
    pub fn new(width: u32, height: u32, pixel_format: u32, matrix: ColorMatrix) -> Option<Self> {
        if width == 0 || height == 0 || !matches!(pixel_format, kCVPixelFormatType_32BGRA | kCVPixelFormatType_OneComponent8
            | kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange | kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) {
            return None;
        }
        Some(Self { width, height, pixel_format, matrix, spare: Arc::default() })
    }

    pub fn release_unused(&self) {
        if let Ok(mut spare) = self.spare.lock() { *spare = None; }
    }

    /// The caller must write every pixel before publishing the frame.
    pub fn next_for_overwrite(&self) -> Option<PixelBufferMut> {
        let recycle = Arc::downgrade(&self.spare);
        let planes = self.spare.try_lock().ok().and_then(|mut slot| slot.take());
        if let Some(planes) = planes {
            return Some(PixelBufferMut(Inner {
                width: self.width as usize,
                height: self.height as usize,
                format: self.pixel_format,
                matrix: self.matrix,
                planes: OnceLock::from(planes),
                gpu: None,
                recycle,
                readback: Mutex::new(()),
            }));
        }
        let mut frame = self.next_mut()?;
        frame.0.recycle = recycle;
        Some(frame)
    }

    pub fn next(&self) -> Option<PixelBuffer> {
        self.next_mut().map(PixelBufferMut::into_shared)
    }

    pub fn next_mut(&self) -> Option<PixelBufferMut> {
        PixelBufferMut::new(self.width, self.height, self.pixel_format, self.matrix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_has_half_size_chroma_plane() {
        let pool = BufferPool::new(1281, 721, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, ColorMatrix::Bt709).unwrap();
        let frame = pool.next().unwrap();
        assert!(frame.is_planar() && !frame.is_bt601());
        let lock = frame.lock_read().unwrap();
        let (y, uv) = (lock.plane(0).unwrap(), lock.plane(1).unwrap());
        assert_eq!((y.width, y.height, y.stride), (1281, 721, 1281));
        assert_eq!((uv.width, uv.height, uv.stride), (641, 361, 1282));
        assert!(lock.plane(2).is_none());
    }

    #[test]
    fn written_pixels_survive_sharing() {
        let mut buf = PixelBufferMut::new(2, 2, kCVPixelFormatType_32BGRA, ColorMatrix::Bt709).unwrap();
        buf.lock().unwrap().plane_mut(0).unwrap().data[4] = 200;
        let shared = buf.into_shared();
        assert_eq!(shared.lock_read().unwrap().plane(0).unwrap().row(0, 8)[4], 200);
        assert_eq!(shared.clone(), shared);
    }

    #[test]
    fn overwrite_pool_waits_for_the_last_reader() {
        let pool = BufferPool::new(64, 32, kCVPixelFormatType_32BGRA, ColorMatrix::Bt709).unwrap();
        let mut first = pool.next_for_overwrite().unwrap();
        first.lock().unwrap().plane_mut(0).unwrap().data[0] = 42;
        let frame = first.into_shared();
        let reader = frame.clone();
        drop(frame);
        let second = pool.next_for_overwrite().unwrap();
        assert_eq!(reader.lock_read().unwrap().plane(0).unwrap().data[0], 42);
        assert!(pool.spare.lock().unwrap().is_none());
        drop(reader);
        let recycled = pool.next_for_overwrite().unwrap().into_shared();
        assert_eq!(recycled.lock_read().unwrap().plane(0).unwrap().data[0], 42);
        drop(second);
        pool.release_unused();
        assert!(pool.spare.lock().unwrap().is_none());
        drop(pool);
        assert_eq!(recycled.lock_read().unwrap().plane(0).unwrap().data[0], 42);
    }

    #[test]
    fn rejects_empty_and_unknown_formats() {
        assert!(BufferPool::new(0, 10, kCVPixelFormatType_32BGRA, ColorMatrix::Bt709).is_none());
        assert!(BufferPool::new(10, 10, 0, ColorMatrix::Bt709).is_none());
    }
}
