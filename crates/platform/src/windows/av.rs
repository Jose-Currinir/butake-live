//! Archivos de vídeo con Media Foundation (`IMFSourceReader`): la imagen sale
//! en RGB32 (BGRX) por el procesador de vídeo y el audio en float de 32 bits,
//! a la frecuencia y canales del archivo.

use super::camera::{current_size, sample_image};
use super::cv::{BufferPool, Format, PixelBuffer};
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSourceReader, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ANY_STREAM, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Audio, MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::core::HSTRING;

/// Tamaño (ancho, alto) y si hay que girarlo 90°.
pub type Geometry = ((f64, f64), bool);

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn unpack(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

fn reader(path: &str) -> windows::core::Result<IMFSourceReader> {
    super::capture::com_init();
    super::aac::startup().map_err(|hr| windows::core::Error::from_hresult(windows::core::HRESULT(hr)))?;
    // SAFETY: atributos propios y una ruta que vive durante la llamada.
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
        // Decodifica y convierte a RGB32 (y deshace el entrelazado).
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes)
    }
}

pub struct Asset {
    path: String,
}

impl Asset {
    pub fn open(path: &str) -> Self {
        Self { path: path.to_owned() }
    }

    /// Geometría de la primera pista de vídeo.
    pub fn video_size(&self) -> Option<Geometry> {
        let reader = reader(&self.path).ok()?;
        // SAFETY: lectura de atributos del tipo nativo de la pista.
        unsafe {
            let native = reader.GetNativeMediaType(VIDEO, 0).ok()?;
            let (w, h) = unpack(native.GetUINT64(&MF_MT_FRAME_SIZE).ok()?);
            let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
            (w > 0 && h > 0).then_some(((f64::from(w), f64::from(h)), rotation == 90 || rotation == 270))
        }
    }

    /// Como `video_size`, para quien lo pida con este nombre.
    pub fn video_geometry(&self) -> Option<Geometry> {
        self.video_size()
    }
}

/// Lo que sale de una pasada por el archivo.
pub enum Sample {
    Video { pts: Duration, image: PixelBuffer },
    /// Float intercalado, a `rate` Hz con `channels` canales.
    Audio { pts: Duration, samples: Vec<f32>, rate: u32, channels: u32 },
}

/// Una pasada por el archivo, desde el principio.
pub struct Pass {
    reader: IMFSourceReader,
    size: Option<(u32, u32)>,
    pool: Option<BufferPool>,
    audio: Option<(u32, u32)>,
    flipped: Vec<u8>,
}

// SAFETY: el lector se usa desde un solo hilo a la vez (el del reproductor);
// Media Foundation lo crea en el apartamento multihilo.
unsafe impl Send for Pass {}

impl Pass {
    /// Abre `path`; sin imagen si `with_video` es falso.
    pub fn open(path: &str, with_video: bool) -> Result<Self, String> {
        let open = || -> windows::core::Result<Pass> {
            let reader = reader(path)?;
            // SAFETY: tipos de medio propios; flujos del lector recién creado.
            unsafe {
                reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                let mut size = None;
                if with_video && let Ok(native) = reader.GetNativeMediaType(VIDEO, 0) {
                    let output = MFCreateMediaType()?;
                    output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                    output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                    if reader.SetCurrentMediaType(VIDEO, None, &output).is_ok() {
                        reader.SetStreamSelection(VIDEO, true)?;
                        let current = reader.GetCurrentMediaType(VIDEO).unwrap_or(native);
                        size = current.GetUINT64(&MF_MT_FRAME_SIZE).ok().map(unpack).filter(|(w, h)| *w > 0 && *h > 0);
                    }
                }
                let mut audio = None;
                if reader.GetNativeMediaType(AUDIO, 0).is_ok() {
                    let output: IMFMediaType = MFCreateMediaType()?;
                    output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                    if reader.SetCurrentMediaType(AUDIO, None, &output).is_ok() {
                        reader.SetStreamSelection(AUDIO, true)?;
                        let current = reader.GetCurrentMediaType(AUDIO)?;
                        let rate = current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000);
                        let channels = current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2);
                        audio = (rate > 0 && channels > 0).then_some((rate, channels));
                    }
                }
                let pool = size.map(|(w, h)| BufferPool::new(w, h, Format::Bgrx));
                Ok(Pass { reader, size, pool, audio, flipped: Vec::new() })
            }
        };
        let pass = open().map_err(|e| format!("No se pudo abrir el vídeo {path}: {e}"))?;
        if pass.size.is_none() && pass.audio.is_none() {
            return Err(format!("El vídeo {path} no tiene imagen ni audio que se puedan leer"));
        }
        Ok(pass)
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub fn has_video(&self) -> bool {
        self.size.is_some()
    }

    /// La siguiente muestra (imagen o audio) en orden de lectura; `None` al
    /// final del archivo o si falla.
    pub fn next(&mut self) -> Option<Sample> {
        loop {
            let (mut stream, mut flags, mut time) = (0u32, 0u32, 0i64);
            let mut sample = None;
            // SAFETY: lectura síncrona; salidas locales.
            let read = unsafe {
                self.reader.ReadSample(
                    MF_SOURCE_READER_ANY_STREAM.0 as u32,
                    0,
                    Some(&mut stream),
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )
            };
            if read.is_err() || flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return None;
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0
                && self.size.is_some()
                && let Some(new) = current_size(&self.reader, VIDEO)
                && Some(new) != self.size
            {
                log::info!("El vídeo cambió de tamaño: {}×{}", new.0, new.1);
                self.size = Some(new);
                self.pool = Some(BufferPool::new(new.0, new.1, Format::Bgrx));
            }
            let pts = Duration::from_nanos(time.max(0) as u64 * 100);
            let Some(sample) = sample else {
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 && self.all_ended(stream) {
                    return None;
                }
                continue;
            };
            // SAFETY: lectura del tipo actual del flujo de vídeo.
            let is_video = unsafe { self.reader.GetCurrentMediaType(stream) }
                .and_then(|t| unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) })
                .is_ok_and(|major| major == MFMediaType_Video);
            if is_video {
                let (Some(size), Some(pool)) = (self.size, &self.pool) else { continue };
                let reader = &self.reader;
                let stride = || {
                    // SAFETY: lectura de un atributo del tipo actual.
                    unsafe { reader.GetCurrentMediaType(VIDEO).and_then(|t| t.GetUINT32(&MF_MT_DEFAULT_STRIDE)) }
                        .ok()
                        .map(|s| s as i32)
                };
                match sample_image(&sample, size, pool, &mut self.flipped, stride) {
                    Ok(Some(image)) => return Some(Sample::Video { pts, image }),
                    Ok(None) => continue,
                    Err(_) => return None,
                }
            }
            let (rate, channels) = self.audio?;
            // SAFETY: el búfer queda bloqueado mientras se copia.
            let samples = unsafe {
                let Ok(buffer) = sample.ConvertToContiguousBuffer() else { continue };
                let mut data = std::ptr::null_mut();
                let mut len = 0u32;
                if buffer.Lock(&mut data, None, Some(&mut len)).is_err() {
                    continue;
                }
                let count = len as usize / 4;
                let out = std::slice::from_raw_parts(data.cast::<f32>(), count).to_vec();
                let _ = buffer.Unlock();
                out
            };
            return Some(Sample::Audio { pts, samples, rate, channels });
        }
    }

    /// ¿Acabaron todos los flujos elegidos? (Se marca el que acaba de terminar.)
    fn all_ended(&mut self, stream: u32) -> bool {
        // SAFETY: deja de leer el flujo terminado.
        let _ = unsafe { self.reader.SetStreamSelection(stream, false) };
        // SAFETY: consulta de selección de flujos del lector.
        let selected = |index: u32| unsafe { self.reader.GetStreamSelection(index) }.is_ok_and(|b| b.as_bool());
        !(self.size.is_some() && selected(VIDEO)) && !(self.audio.is_some() && selected(AUDIO))
    }
}
