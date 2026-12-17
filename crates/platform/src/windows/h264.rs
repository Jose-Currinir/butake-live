//! Codificador H.264 o HEVC con Media Foundation (el equivalente de VideoToolbox).
//!
//! Busca los MFT de la GPU (NVENC, AMF, Quick Sync; asíncronos) y, si no hay o
//! fallan, el de Microsoft por software (síncrono). La entrada es NV12 en
//! memoria (`render::Renderer::to_nv12`) y la salida, H.264 en formato Annex B
//! (con códigos de inicio): el motor lo pasa a AVCC para FLV y MP4.
//!
//! Se pide baja latencia y sin fotogramas B, así que el orden de decodificación
//! es el de presentación (DTS = PTS).

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonBufferSize, METransformDrainComplete, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_PRIMARIES,
    MFT_MESSAGE_COMMAND_DRAIN, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame,
    CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate, IMFMediaEventGenerator, IMFSample, IMFTransform,
    METransformHaveOutput, METransformNeedInput, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_YUV_MATRIX, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Video, MFNominalRange_16_235, MFSampleExtension_CleanPoint, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFT_ENUM_ADAPTER_LUID, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR, eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncCommonRateControlMode_Quality, CODECAPI_AVEncCommonQuality,
    eAVEncH264VProfile_Base, eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH265VProfile_Main_420_8,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Interface, PWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Baseline,
    Main,
    High,
}

#[derive(Clone, Debug)]
pub struct H264Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// Fotogramas entre keyframes.
    pub gop_frames: u32,
    /// Probar primero los de la GPU.
    pub hardware: bool,
    pub profile: Profile,
    /// Bitrate constante (si no, medio con picos de 1,5×).
    pub cbr: bool,
    /// Grabación a calidad constante (0–100), como en macOS. Si el
    /// codificador no lo admite, se queda en bitrate medio.
    pub quality: Option<u32>,
    /// En directo: sin cola de fotogramas en el codificador. Al grabar puede
    /// mirar por delante y comprimir mejor.
    pub low_latency: bool,
    /// HEVC (H.265, perfil Main) en vez de H.264. `profile` no se usa.
    pub hevc: bool,
}

impl H264Config {
    fn codec(&self) -> &'static str {
        if self.hevc { "HEVC" } else { "H.264" }
    }
}

/// Un fotograma codificado.
pub struct Encoded {
    /// NAL units con códigos de inicio (Annex B).
    pub annexb: Vec<u8>,
    pub keyframe: bool,
    /// Tiempo de presentación en unidades de 100 ns.
    pub pts: i64,
}

pub type EncodedSink = Box<dyn FnMut(Encoded) + Send>;

enum Command {
    Frame { nv12: Vec<u8>, pts: i64, duration: i64, keyframe: bool },
    /// Despierta al hilo para que aplique el bitrate pendiente.
    Bitrate,
}

/// Fotogramas en cola como mucho: si el codificador no da abasto se descartan
/// (y se cuentan) en vez de acumular retraso.
const QUEUE: usize = 4;

/// Al cerrar, lo más que se espera a que salga lo pendiente.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

pub struct H264Encoder {
    tx: std::sync::Mutex<Option<SyncSender<Command>>>,
    thread: std::sync::Mutex<Option<JoinHandle<()>>>,
    name: String,
    hardware: bool,
    failed: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    /// Bytes de un fotograma NV12 del tamaño configurado.
    frame_bytes: usize,
    /// Búferes ya entregados al MFT, para el siguiente fotograma.
    spare: Spare,
    /// Bitrate pedido que el hilo aún no aplicó (0: ninguno). Así cambiarlo no
    /// espera a que haya sitio en la cola (se pide con candados del motor tomados).
    bitrate: Arc<AtomicU32>,
}

type Spare = Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

/// Búferes libres guardados como mucho.
const SPARE: usize = 4;

fn recycle(spare: &Spare, buffer: Vec<u8>) {
    let mut free = spare.lock().unwrap_or_else(|e| e.into_inner());
    if free.len() < SPARE {
        free.push(buffer);
    }
}

impl H264Encoder {
    /// Abre el codificador. Espera (como mucho 10 s) a que acepte la configuración.
    pub fn start(cfg: &H264Config, sink: EncodedSink) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel::<Command>(QUEUE);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(String, bool), String>>();
        let failed = Arc::new(AtomicBool::new(false));
        let thread_failed = failed.clone();
        let frame_bytes = cfg.width as usize * cfg.height as usize * 3 / 2;
        let codec = cfg.codec();
        let cfg = cfg.clone();
        let spare = Spare::default();
        let thread_spare = spare.clone();
        let bitrate = Arc::new(AtomicU32::new(0));
        let thread_bitrate = bitrate.clone();
        let thread = std::thread::Builder::new()
            .name("butake-live-h264".into())
            .spawn(move || {
                super::capture::com_init();
                let mut encoder = match Mft::open(&cfg) {
                    Ok(encoder) => {
                        let _ = ready_tx.send(Ok((encoder.name.clone(), encoder.is_async)));
                        encoder
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let mut sink = sink;
                encoder.spare = Some(thread_spare);
                encoder.bitrate = Some(thread_bitrate);
                let result = if encoder.is_async { encoder.run_async(&rx, &mut sink) } else { encoder.run_sync(&rx, &mut sink) };
                if let Err(e) = result {
                    log::error!("El codificador {} ({}) falló: {e}", cfg.codec(), encoder.name);
                    thread_failed.store(true, Ordering::Relaxed);
                }
                encoder.close();
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok((name, hardware))) => {
                log::info!("Codificador {codec}: {name} ({})", if hardware { "hardware" } else { "software" });
                Ok(Self { tx: std::sync::Mutex::new(Some(tx)), thread: std::sync::Mutex::new(Some(thread)), name, hardware, failed, dropped: Arc::default(), frame_bytes, spare, bitrate })
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(format!("el codificador {codec} no respondió")),
        }
    }

    /// Manda un fotograma NV12 (`width * height * 3 / 2` bytes). `false` si se
    /// descartó porque la cola estaba llena o el codificador falló.
    pub fn submit(&self, nv12: Vec<u8>, pts: i64, duration: i64, keyframe: bool) -> bool {
        let tx = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = tx.as_ref() else { return false };
        // Otro tamaño haría leer al MFT fuera del búfer.
        if nv12.len() != self.frame_bytes {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        match tx.try_send(Command::Frame { nv12, pts, duration, keyframe }) {
            Ok(()) => true,
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Cierra la entrada y espera a que salga todo lo que el codificador aún
    /// tenía (los últimos fotogramas de una grabación). Después no acepta más.
    pub fn finish(&self) {
        // Al cerrarse el canal, el hilo codifica lo pendiente, vacía el MFT y lo libera.
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }

    /// Un búfer para el siguiente fotograma (uno ya usado si hay).
    pub fn spare_buffer(&self) -> Vec<u8> {
        self.spare.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default()
    }

    pub fn set_bitrate(&self, kbps: u32) {
        self.bitrate.store(kbps.max(1), Ordering::Relaxed);
        // Sólo despierta al hilo; con la cola llena lo aplica con el siguiente fotograma.
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.try_send(Command::Bitrate);
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for H264Encoder {
    /// Sin esperar: el hilo vacía el codificador por su cuenta. Soltarlo
    /// suele ocurrir con candados del motor tomados.
    fn drop(&mut self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

struct Mft {
    mft: IMFTransform,
    codec: Option<ICodecAPI>,
    events: Option<IMFMediaEventGenerator>,
    activate: IMFActivate,
    name: String,
    is_async: bool,
    input: u32,
    output: u32,
    provides_samples: bool,
    out_size: u32,
    cfg: H264Config,
    spare: Option<Spare>,
    bitrate: Option<Arc<AtomicU32>>,
}

fn activates(flags: MFT_ENUM_FLAG, hevc: bool) -> Vec<IMFActivate> {
    let subtype = if hevc { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
    let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MFTEnumEx devuelve `count` activadores en un arreglo de
    // CoTaskMemAlloc: se toma cada uno y se libera el arreglo.
    unsafe {
        if MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&output), &mut array, &mut count).is_err() {
            return Vec::new();
        }
        let list = (0..count as usize).filter_map(|i| std::ptr::read(array.add(i))).collect();
        if !array.is_null() {
            CoTaskMemFree(Some(array as *const _));
        }
        list
    }
}

/// La GPU de un codificador por hardware (`MFT_ENUM_ADAPTER_LUID`).
fn adapter_luid(activate: &IMFActivate) -> Option<u64> {
    // SAFETY: lectura de un atributo del activador.
    unsafe { activate.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok() }
}

fn friendly_name(activate: &IMFActivate) -> String {
    let mut value = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: cadena de CoTaskMemAlloc que se copia y se libera.
    unsafe {
        if activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut value, &mut len).is_err() || value.is_null() {
            return "Media Foundation".into();
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(value.0, len as usize));
        CoTaskMemFree(Some(value.0 as *const _));
        name
    }
}

/// ¿Trae `annexb` algún SPS (NAL de tipo 7 en H.264, 33 en HEVC)?
fn has_sps(annexb: &[u8], hevc: bool) -> bool {
    annexb.windows(4).any(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && if hevc { (w[3] >> 1) & 0x3f == 33 } else { w[3] & 0x1f == 7 })
}

fn pack(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

impl Mft {
    fn open(cfg: &H264Config) -> Result<Self, String> {
        super::aac::startup().map_err(|hr| format!("Media Foundation: {hr:#x}"))?;
        let mut candidates = Vec::new();
        if cfg.hardware {
            let mut hardware = activates(MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0), cfg.hevc);
            // Primero el de la GPU con la que se compone (portátiles con dos).
            if let Some(luid) = super::d3d::device().map(|d| d.luid) {
                hardware.sort_by_key(|a| adapter_luid(a) != Some(luid));
            }
            candidates.extend(hardware);
        }
        candidates.extend(activates(MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0), cfg.hevc));
        let mut errors = Vec::new();
        for activate in candidates {
            let name = friendly_name(&activate);
            match Self::configure(activate, name.clone(), cfg) {
                Ok(mft) => return Ok(mft),
                Err(e) => {
                    log::warn!("Codificador {} «{name}» descartado: {e}", cfg.codec());
                    errors.push(format!("{name}: {e}"));
                }
            }
        }
        if errors.is_empty() {
            Err(format!("no hay ningún codificador {} en este equipo", cfg.codec()))
        } else {
            Err(errors.join("; "))
        }
    }

    fn configure(activate: IMFActivate, name: String, cfg: &H264Config) -> Result<Self, String> {
        let release = activate.clone();
        let setup = || -> windows::core::Result<Mft> {
            // SAFETY: objetos de Media Foundation de este hilo; las cadenas y
            // los tipos se crean aquí y viven mientras se usan.
            unsafe {
                let mft: IMFTransform = activate.ActivateObject()?;
                let attributes = mft.GetAttributes().ok();
                let is_async = attributes.as_ref().is_some_and(|a| a.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0);
                if is_async && let Some(attributes) = &attributes {
                    attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                }
                let (mut input, mut output) = ([0u32], [0u32]);
                if mft.GetStreamIDs(&mut input, &mut output).is_err() {
                    (input, output) = ([0], [0]);
                }
                let (input, output) = (input[0], output[0]);
                let codec = mft.cast::<ICodecAPI>().ok();
                let bps = cfg.bitrate_kbps.max(100) * 1000;
                if let Some(codec) = &codec {
                    // No todos los codificadores admiten todo: lo que no, se ignora.
                    let quality = cfg.quality.filter(|_| !cfg.cbr).is_some_and(|q| {
                        codec
                            .SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_Quality.0 as u32))
                            .and_then(|()| codec.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(q.min(100))))
                            .is_ok()
                    });
                    if !quality {
                        let mode = if cfg.cbr { eAVEncCommonRateControlMode_CBR } else { eAVEncCommonRateControlMode_PeakConstrainedVBR };
                        let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(mode.0 as u32));
                    }
                    let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps));
                    if !cfg.cbr {
                        let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(bps / 2 * 3));
                    }
                    let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                    let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(cfg.low_latency));
                    // Antes de los tipos: algunos codificadores (el de Microsoft)
                    // sólo atienden lo que se fija antes de `SetOutputType`.
                    let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(cfg.gop_frames.max(1)));
                    // Búfer de un segundo: limita los picos que atascan el RTMP.
                    let _ = codec.SetValue(&CODECAPI_AVEncCommonBufferSize, &VARIANT::from(bps));
                }
                let size = pack(cfg.width, cfg.height);
                let rate = pack(cfg.fps.max(1), 1);
                let out_type = MFCreateMediaType()?;
                out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                out_type.SetGUID(&MF_MT_SUBTYPE, if cfg.hevc { &MFVideoFormat_HEVC } else { &MFVideoFormat_H264 })?;
                out_type.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
                out_type.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
                out_type.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
                out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                let profile = match cfg.profile {
                    _ if cfg.hevc => eAVEncH265VProfile_Main_420_8.0,
                    Profile::Baseline => eAVEncH264VProfile_Base.0,
                    Profile::Main => eAVEncH264VProfile_Main.0,
                    Profile::High => eAVEncH264VProfile_High.0,
                };
                out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
                // Color en el flujo (VUI): sin esto, algunos reproductores
                // suponen BT.601 y los colores salen algo desviados.
                for (key, value) in [
                    (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32),
                    (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32),
                    (&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32),
                    (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32),
                ] {
                    let _ = out_type.SetUINT32(key, value);
                }
                mft.SetOutputType(output, &out_type, 0)?;
                let in_type = MFCreateMediaType()?;
                in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
                in_type.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
                in_type.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
                in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                in_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                in_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                let _ = in_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                mft.SetInputType(input, &in_type, 0)?;
                if let Some(codec) = &codec {
                    let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(cfg.gop_frames.max(1)));
                }
                let info = mft.GetOutputStreamInfo(output)?;
                let events = if is_async { Some(mft.cast::<IMFMediaEventGenerator>()?) } else { None };
                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
                Ok(Mft {
                    mft,
                    codec,
                    events,
                    activate,
                    name,
                    is_async,
                    input,
                    output,
                    provides_samples: info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0,
                    out_size: info.cbSize.max(cfg.width * cfg.height),
                    cfg: cfg.clone(),
                    spare: None,
                    bitrate: None,
                })
            }
        };
        // Si falla a medias, el MFT activado se suelta (en la GPU las
        // sesiones de NVENC, AMF o Quick Sync son pocas).
        setup().map_err(|e| {
            // SAFETY: liberar el objeto de un activador es válido aunque no
            // llegara a activarse.
            let _ = unsafe { release.ShutdownObject() };
            e.to_string()
        })
    }

    fn set_bitrate(&self, kbps: u32) {
        if let Some(codec) = &self.codec {
            let bps = kbps.max(100) * 1000;
            // SAFETY: valor VARIANT local durante la llamada.
            unsafe {
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps));
                if !self.cfg.cbr {
                    let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(bps / 2 * 3));
                }
            }
        }
    }

    /// Aplica el bitrate pendiente, si lo hay.
    fn apply_bitrate(&self) {
        if let Some(kbps) = self.bitrate.as_ref().map(|b| b.swap(0, Ordering::Relaxed)).filter(|&k| k > 0) {
            self.set_bitrate(kbps);
        }
    }

    fn feed(&self, nv12: &[u8], pts: i64, duration: i64, keyframe: bool) -> windows::core::Result<()> {
        self.apply_bitrate();
        // SAFETY: el búfer tiene `len` bytes de capacidad y se escribe entre
        // Lock y Unlock; la muestra es local.
        unsafe {
            if keyframe && let Some(codec) = &self.codec {
                let _ = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
            let len = nv12.len() as u32;
            let buffer = MFCreateMemoryBuffer(len)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), data, nv12.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            self.mft.ProcessInput(self.input, &sample, 0)
        }
    }

    /// Saca un fotograma codificado. `Ok(false)` si el codificador necesita más entrada.
    /// Recoge una salida del MFT. `false` si aún no tiene ninguna.
    fn pull(&mut self, sink: &mut EncodedSink) -> windows::core::Result<bool> {
        // Tras un cambio de tipo (Quick Sync y AMD lo avisan con la primera
        // salida) se vuelve a pedir enseguida: en el modo asíncrono, el aviso de
        // «hay salida» ya se gastó, y esa salida es el primer keyframe.
        for _ in 0..3 {
            if let Some(got) = self.pull_once(sink)? {
                return Ok(got);
            }
        }
        Ok(true)
    }

    /// Como `pull`; `None` si el MFT cambió su tipo de salida (hay que repetir).
    fn pull_once(&mut self, sink: &mut EncodedSink) -> windows::core::Result<Option<bool>> {
        // SAFETY: si el MFT no da sus muestras, se le pasa una con un búfer de
        // `out_size`; los campos ManuallyDrop se sueltan siempre; el búfer se
        // lee entre Lock y Unlock.
        unsafe {
            let sample: Option<IMFSample> = if self.provides_samples {
                None
            } else {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
                Some(sample)
            };
            let mut out = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output,
                pSample: ManuallyDrop::new(sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = self.mft.ProcessOutput(0, &mut out, &mut status);
            let sample = ManuallyDrop::take(&mut out[0].pSample);
            drop(ManuallyDrop::take(&mut out[0].pEvents));
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(Some(false)),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // El codificador cambió su tipo de salida: se acepta el que propone.
                    let proposed = self.mft.GetOutputAvailableType(self.output, 0)?;
                    self.mft.SetOutputType(self.output, &proposed, 0)?;
                    let info = self.mft.GetOutputStreamInfo(self.output)?;
                    self.provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                    self.out_size = info.cbSize.max(self.cfg.width * self.cfg.height);
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
            let Some(sample) = sample else { return Ok(Some(true)) };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let annexb = std::slice::from_raw_parts(data, len as usize).to_vec();
            buffer.Unlock()?;
            let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let pts = sample.GetSampleTime().unwrap_or(0);
            let mut annexb = annexb;
            if keyframe && !has_sps(&annexb, self.cfg.hevc) {
                // Algunos codificadores sólo dan los parámetros (SPS, PPS y,
                // en HEVC, VPS) en el tipo de salida.
                if let Ok(header) = self.sequence_header() {
                    annexb.splice(0..0, header);
                }
            }
            if !annexb.is_empty() {
                sink(Encoded { annexb, keyframe, pts });
            }
            Ok(Some(true))
        }
    }

    /// SPS y PPS (Annex B) del tipo de salida actual.
    fn sequence_header(&self) -> windows::core::Result<Vec<u8>> {
        // SAFETY: el blob se copia en un búfer de su tamaño exacto.
        unsafe {
            let current = self.mft.GetOutputCurrentType(self.output)?;
            let size = current.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
            let mut blob = vec![0u8; size as usize];
            current.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None)?;
            Ok(blob)
        }
    }

    /// MFT síncrono: cada fotograma se entrega y se recoge lo que haya listo.
    fn run_sync(&mut self, rx: &Receiver<Command>, sink: &mut EncodedSink) -> windows::core::Result<()> {
        while let Ok(command) = rx.recv() {
            match command {
                Command::Bitrate => self.apply_bitrate(),
                Command::Frame { nv12, pts, duration, keyframe } => {
                    self.feed(&nv12, pts, duration, keyframe)?;
                    self.give_back(nv12);
                    while self.pull(sink)? {}
                }
            }
        }
        // Lo que el MFT aún retiene sale con un vaciado.
        // SAFETY: mensajes al MFT de este hilo.
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        while self.pull(sink)? {}
        Ok(())
    }

    /// MFT asíncrono (los de la GPU): el MFT avisa con eventos cuándo quiere
    /// entrada y cuándo tiene salida.
    fn run_async(&mut self, rx: &Receiver<Command>, sink: &mut EncodedSink) -> windows::core::Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        let mut pending: VecDeque<(Vec<u8>, i64, i64, bool)> = VecDeque::new();
        let mut wanted = 0u32;
        let mut open = true;
        let mut closing: Option<Instant> = None;
        while open || !pending.is_empty() {
            if closing.is_some_and(|t| t.elapsed() > CLOSE_WAIT) {
                break;
            }
            loop {
                match rx.try_recv() {
                    Ok(Command::Bitrate) => self.apply_bitrate(),
                    Ok(Command::Frame { nv12, pts, duration, keyframe }) => {
                        // Si se descarta el que pedía keyframe, lo pide el siguiente.
                        let mut keyframe = keyframe;
                        if pending.len() >= QUEUE
                            && let Some(dropped) = pending.pop_front()
                        {
                            keyframe |= dropped.3;
                        }
                        pending.push_back((nv12, pts, duration, keyframe));
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // Se codifica lo que quedó en cola (como mucho `CLOSE_WAIT`).
                        if open {
                            open = false;
                            closing = Some(Instant::now());
                        }
                        break;
                    }
                }
            }
            // SAFETY: consulta de eventos sin esperar.
            let event = unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) };
            let mut busy = false;
            match event {
                Ok(event) => {
                    busy = true;
                    // SAFETY: evento válido recién recibido.
                    let kind = unsafe { event.GetType()? };
                    if kind == METransformNeedInput.0 as u32 {
                        wanted += 1;
                    } else if kind == METransformHaveOutput.0 as u32 {
                        self.pull(sink)?;
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {}
                Err(e) => return Err(e),
            }
            while wanted > 0
                && let Some((nv12, pts, duration, keyframe)) = pending.pop_front()
            {
                self.feed(&nv12, pts, duration, keyframe)?;
                self.give_back(nv12);
                wanted -= 1;
                busy = true;
            }
            if !busy {
                if wanted > 0 && pending.is_empty() && open {
                    // Espera al siguiente fotograma sin dar vueltas en vacío.
                    match rx.recv_timeout(Duration::from_millis(5)) {
                        Ok(Command::Bitrate) => self.apply_bitrate(),
                        Ok(Command::Frame { nv12, pts, duration, keyframe }) => pending.push_back((nv12, pts, duration, keyframe)),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            if open {
                                open = false;
                                closing = Some(Instant::now());
                            }
                        }
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        // Vacía el MFT: avisa con METransformHaveOutput por lo que retenía y
        // con METransformDrainComplete al acabar.
        // SAFETY: mensajes al MFT de este hilo; eventos consultados sin esperar.
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            let deadline = Instant::now() + CLOSE_WAIT;
            while Instant::now() < deadline {
                match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(event) => {
                        let kind = event.GetType()?;
                        if kind == METransformHaveOutput.0 as u32 {
                            self.pull(sink)?;
                        } else if kind == METransformDrainComplete.0 as u32 {
                            break;
                        }
                    }
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => std::thread::sleep(Duration::from_millis(1)),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    fn give_back(&self, buffer: Vec<u8>) {
        if let Some(spare) = &self.spare {
            recycle(spare, buffer);
        }
    }

    fn close(&self) {
        // SAFETY: mensajes de cierre al MFT de este hilo.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}
