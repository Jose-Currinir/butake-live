//! Cámaras con Media Foundation (el equivalente de AVCaptureSession).
//!
//! Se abre la cámara con un `IMFSourceReader` que convierte a RGB32 (BGRX) con
//! el procesador de vídeo de Media Foundation, y un hilo propio lee los frames
//! y los sube a una textura del dispositivo D3D11 compartido.

use super::cv::{BufferPool, Format, PixelBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::{
    MF_LOW_LATENCY, MFVideoFormat_MJPG, MFVideoFormat_NV12, MFVideoFormat_YUY2,
    IMF2DBuffer2, IMFActivate, IMFSample, MF2DBuffer_LockFlags_Read, IMFAttributes, IMFMediaSource, IMFMediaType, IMFSourceReader, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, Interface, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// Enlace simbólico del dispositivo: estable mientras siga conectado al mismo puerto.
    pub id: String,
    pub name: String,
}

fn string_attr(activate: &IMFActivate, key: &GUID) -> String {
    let mut value = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: GetAllocatedString reserva con CoTaskMemAlloc; se copia y se libera.
    unsafe {
        if activate.GetAllocatedString(key, &mut value, &mut len).is_err() || value.is_null() {
            return String::new();
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(value.0, len as usize));
        CoTaskMemFree(Some(value.0 as *const _));
        text
    }
}

/// Las cámaras conectadas, con su activador.
fn devices() -> Vec<(Camera, IMFActivate)> {
    if super::aac::startup().is_err() {
        return Vec::new();
    }
    let enumerate = || -> windows::core::Result<Vec<(Camera, IMFActivate)>> {
        // SAFETY: atributos propios; MFEnumDeviceSources devuelve un arreglo de
        // `count` activadores reservado con CoTaskMemAlloc: se toma cada uno
        // (pasa a ser nuestro) y luego se libera el arreglo.
        unsafe {
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
            attributes.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
            let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFEnumDeviceSources(&attributes, &mut array, &mut count)?;
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count as usize {
                if let Some(activate) = std::ptr::read(array.add(i)) {
                    let camera = Camera {
                        id: string_attr(&activate, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK),
                        name: string_attr(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME),
                    };
                    out.push((camera, activate));
                }
            }
            if !array.is_null() {
                CoTaskMemFree(Some(array as *const _));
            }
            Ok(out)
        }
    };
    super::capture::com_init();
    enumerate().unwrap_or_else(|e| {
        log::warn!("No se pudieron listar las cámaras: {e}");
        Vec::new()
    })
}

pub fn cameras() -> Vec<Camera> {
    devices().into_iter().map(|(camera, _)| camera).collect()
}

/// Recibe cada frame nuevo en el hilo de la cámara.
pub type FrameSink = Box<dyn Fn(PixelBuffer) + Send>;

/// Cámara abierta. Se cierra al soltarla.
pub struct CameraCapture {
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// La fuente, para cerrarla desde fuera: `ReadSample` no tiene tiempo
    /// límite y una cámara colgada no soltaría nunca el hilo ni el dispositivo.
    source: Arc<std::sync::Mutex<Option<SharedSource>>>,
}

/// Fuente de Media Foundation compartida con el hilo de la cámara.
struct SharedSource(IMFMediaSource);

// SAFETY: las fuentes de Media Foundation son de libre hilo (MTA); desde
// fuera sólo se llama a `Shutdown`, que está pensada para cortar lecturas en curso.
unsafe impl Send for SharedSource {}

/// Cierra la fuente: una lectura en curso vuelve con MF_E_SHUTDOWN.
fn shutdown(source: &std::sync::Mutex<Option<SharedSource>>) {
    if let Some(SharedSource(source)) = source.lock().unwrap_or_else(|e| e.into_inner()).take() {
        // SAFETY: fuente válida; cerrarla dos veces sólo devuelve un error.
        unsafe {
            let _ = source.Shutdown();
        }
    }
}

impl CameraCapture {
    /// Abre la cámara `id`. Espera (como mucho 5 s) a que la cámara acepte el formato.
    /// `want`: alto y fps del lienzo, para elegir el formato de la cámara.
    pub fn start(id: &str, want: (u32, u32), sink: FrameSink) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (id, thread_stop, thread_failed) = (id.to_string(), stop.clone(), failed.clone());
        let source: Arc<std::sync::Mutex<Option<SharedSource>>> = Arc::default();
        let thread_source = source.clone();
        let thread = std::thread::Builder::new()
            .name("butake-live-camera".into())
            .spawn(move || {
                super::capture::com_init();
                let reader = match open(&id, want) {
                    Ok(opened) => {
                        *thread_source.lock().unwrap_or_else(|e| e.into_inner()) = Some(SharedSource(opened.source.clone()));
                        let _ = ready_tx.send(Ok(()));
                        opened
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                // Al cerrarla, la lectura en curso vuelve con error: no es un fallo.
                if let Err(e) = read_loop(&reader, &sink, &thread_stop)
                    && !thread_stop.load(Ordering::Relaxed)
                {
                    log::warn!("La cámara dejó de entregar imágenes: {e}");
                    thread_failed.store(true, Ordering::Relaxed);
                }
                // Ya no se lee de ella (si no la cerró ya `Drop`).
                shutdown(&thread_source);
                drop(reader);
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self { stop, failed, thread: Some(thread), source }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                shutdown(&source);
                Err("la cámara no respondió".into())
            }
        }
    }

    /// La cámara se desconectó o dio un error.
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed) || self.thread.as_ref().is_some_and(JoinHandle::is_finished)
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Corta una lectura que no vuelve (cámara colgada o tomada por otra app).
        shutdown(&self.source);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Reader {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    width: u32,
    height: u32,
}

const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn unpack(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

/// Formato nativo para un lienzo de `want` (alto, fps): el mayor que no pasa
/// de ese alto (ni de 1080p), con los fps más cercanos a los del lienzo. Si
/// ninguno cabe, el más pequeño. Así se evita el 4K a 5 fps de muchas webcams
/// y no se decodifica un 1080p para un lienzo de 720p.
fn best_native(reader: &IMFSourceReader, want: (u32, u32)) -> Option<IMFMediaType> {
    let (want_height, want_fps) = (want.0.clamp(360, 1080), want.1.clamp(15, 60));
    let mut best: Option<((bool, bool, i64, u32, u8), IMFMediaType)> = None;
    for index in 0..512 {
        // SAFETY: se recorren los tipos nativos hasta que no hay más.
        let Ok(media_type) = (unsafe { reader.GetNativeMediaType(VIDEO_STREAM, index) }) else { break };
        // SAFETY: lectura de atributos de un tipo válido.
        let (size, rate) = unsafe { (media_type.GetUINT64(&MF_MT_FRAME_SIZE), media_type.GetUINT64(&MF_MT_FRAME_RATE)) };
        let Ok((w, h)) = size.map(unpack) else { continue };
        let fps = rate.ok().map(unpack).and_then(|(n, d)| n.checked_div(d)).unwrap_or(0);
        if w > 1920 || h > 1080 {
            continue;
        }
        // A igual tamaño y fps, el que menos cuesta convertir: NV12, YUY2 y por
        // último MJPEG (que hay que descomprimir en la CPU).
        // SAFETY: lectura de un atributo de un tipo válido.
        let subtype = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) }.ok();
        let cost = match subtype {
            Some(s) if s == MFVideoFormat_NV12 => 3,
            Some(s) if s == MFVideoFormat_YUY2 => 2,
            Some(s) if s == MFVideoFormat_MJPG => 0,
            _ => 1,
        };
        let area = i64::from(w) * i64::from(h);
        let fits = h <= want_height;
        // Fluido antes que grande (muchas dan 1080p sólo a 5 fps en YUY2);
        // después, el mayor y con los fps más cercanos a los del lienzo.
        let smooth = fps >= want_fps.min(24);
        let score = (fits, smooth, if fits { area } else { -area }, fps.min(want_fps), cost);
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, media_type));
        }
    }
    best.map(|(_, media_type)| media_type)
}

fn open(id: &str, want: (u32, u32)) -> Result<Reader, String> {
    let (_, activate) = devices().into_iter().find(|(camera, _)| camera.id == id).ok_or("la cámara no está conectada")?;
    let open = || -> windows::core::Result<Reader> {
        // SAFETY: activador y objetos de Media Foundation de este hilo.
        unsafe {
            let source: IMFMediaSource = activate.ActivateObject()?;
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
            // Sin colas de más en el lector: la imagen llega con menos retraso.
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            // El procesador de vídeo convierte NV12/YUY2/MJPEG a RGB32.
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromMediaSource(&source, &attributes)?;
            if let Some(native) = best_native(&reader, want) {
                let _ = reader.SetCurrentMediaType(VIDEO_STREAM, None, &native);
            }
            let current = reader.GetCurrentMediaType(VIDEO_STREAM)?;
            let (width, height) = unpack(current.GetUINT64(&MF_MT_FRAME_SIZE)?);
            let output = MFCreateMediaType()?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
            if let Ok(rate) = current.GetUINT64(&MF_MT_FRAME_RATE) {
                output.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
            }
            reader.SetCurrentMediaType(VIDEO_STREAM, None, &output)?;
            reader.SetStreamSelection(VIDEO_STREAM, true)?;
            Ok(Reader { source, reader, width, height })
        }
    };
    let reader = open().map_err(|e| e.to_string())?;
    log::info!("Cámara abierta: {}×{}", reader.width, reader.height);
    Ok(reader)
}

fn read_loop(reader: &Reader, sink: &FrameSink, stop: &AtomicBool) -> windows::core::Result<()> {
    let mut size = (reader.width, reader.height);
    let mut pool = BufferPool::new(size.0, size.1, Format::Bgrx);
    // Filas al derecho cuando la imagen viene de abajo arriba (paso negativo).
    let mut flipped = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let mut flags = 0u32;
        let mut sample = None;
        // SAFETY: lectura síncrona del flujo de vídeo; salidas locales.
        unsafe { reader.reader.ReadSample(VIDEO_STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))? };
        if flags & (MF_SOURCE_READERF_ERROR.0 as u32 | MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            return Err(windows::core::Error::empty());
        }
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0
            && let Some(new) = current_size(&reader.reader, VIDEO_STREAM)
            && new != size
        {
            log::info!("La cámara cambió de formato: {}×{}", new.0, new.1);
            size = new;
            pool = BufferPool::new(size.0, size.1, Format::Bgrx);
        }
        let Some(sample) = sample else { continue };
        let stride = || {
            // SAFETY: lectura de un atributo del tipo actual.
            unsafe { reader.reader.GetCurrentMediaType(VIDEO_STREAM).and_then(|t| t.GetUINT32(&MF_MT_DEFAULT_STRIDE)) }
                .ok()
                .map(|s| s as i32)
        };
        let Some(image) = sample_image(&sample, size, &pool, &mut flipped, stride)? else {
            continue;
        };
        sink(image);
    }
    Ok(())
}

/// Tamaño del fotograma del tipo actual de `stream` (tras un cambio de formato).
pub(crate) fn current_size(reader: &IMFSourceReader, stream: u32) -> Option<(u32, u32)> {
    // SAFETY: lectura de un atributo del tipo actual.
    let packed = unsafe { reader.GetCurrentMediaType(stream).and_then(|t| t.GetUINT64(&MF_MT_FRAME_SIZE)) }.ok()?;
    Some(unpack(packed)).filter(|(w, h)| *w > 0 && *h > 0)
}

/// Copia un fotograma RGB32 de Media Foundation a una imagen de `pool`. Si la
/// imagen viene de abajo arriba (paso negativo), le da la vuelta en `flipped`.
/// `stride` da `MF_MT_DEFAULT_STRIDE` cuando el búfer no es 2D.
pub(crate) fn sample_image(
    sample: &IMFSample,
    (width, height): (u32, u32),
    pool: &BufferPool,
    flipped: &mut Vec<u8>,
    stride: impl FnOnce() -> Option<i32>,
) -> windows::core::Result<Option<PixelBuffer>> {
    let Some(image) = pool.get() else { return Ok(None) };
    let (row, h) = (width as usize * 4, height as usize);
    // SAFETY: el búfer queda bloqueado mientras se lee y se desbloquea al final;
    // se leen como mucho `h` filas de `|pitch|` bytes, lo que el búfer declara.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        // IMF2DBuffer2 dice también dónde acaba el búfer: cada fila se comprueba
        // antes de leerla (si cambió el formato, el fotograma se salta). Sin él,
        // se lee como búfer plano, que trae su longitud.
        if let Ok(buffer2d) = buffer.cast::<IMF2DBuffer2>() {
            let (mut scan0, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
            let (mut pitch, mut length) = (0i32, 0u32);
            buffer2d.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut scan0, &mut pitch, &mut start, &mut length)?;
            let all = std::slice::from_raw_parts(start as *const u8, length as usize);
            let first = scan0 as usize - start as usize;
            let row_at = |y: usize| -> Option<&[u8]> {
                let offset = first as isize + y as isize * pitch as isize;
                let offset = usize::try_from(offset).ok()?;
                all.get(offset..offset.checked_add(row)?)
            };
            let fits = pitch.unsigned_abs() as usize >= row && h > 0 && row_at(0).is_some() && row_at(h - 1).is_some();
            if fits {
                if pitch > 0 {
                    image.upload(&all[first..first + pitch as usize * (h - 1) + row], pitch as usize);
                } else {
                    flipped.resize(row * h, 0);
                    for y in 0..h {
                        if let Some(line) = row_at(y) {
                            flipped[y * row..(y + 1) * row].copy_from_slice(line);
                        }
                    }
                    image.upload(flipped, row);
                }
            }
            let _ = buffer2d.Unlock2D();
            if !fits {
                return Ok(None);
            }
        } else {
            let mut data = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let stride = stride().unwrap_or(row as i32);
            let all = std::slice::from_raw_parts(data, len as usize);
            if stride < 0 && all.len() >= row * h {
                flipped.resize(row * h, 0);
                for y in 0..h {
                    flipped[y * row..(y + 1) * row].copy_from_slice(&all[(h - 1 - y) * row..(h - y) * row]);
                }
                image.upload(flipped, row);
            } else {
                image.upload(all, stride.unsigned_abs().max(row as u32) as usize);
            }
            let _ = buffer.Unlock();
        }
    }
    Ok(Some(image))
}
