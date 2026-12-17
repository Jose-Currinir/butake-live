//! Codificador de vídeo en Windows: H.264 o HEVC con Media Foundation
//! (`platform::h264`), por la GPU si se puede y si no por software. Si el
//! equipo no tiene codificador HEVC, sigue en H.264 (`is_hevc` lo dice).
//!
//! Recibe NV12 en memoria (el compositor lo convierte en la GPU) y entrega
//! paquetes FLV como el de macOS. Sin fotogramas B (DTS = PTS).
//!
//! TODO(windows): entrada NV12 en texturas D3D11 con `IMFDXGIDeviceManager`,
//! sin pasar por la memoria.

use super::annexb;
use super::flv::{self, MediaPacket};
use crate::config::{EncoderKind, H264Profile, RateControl};
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use platform::h264::{Encoded, EncodedSink, H264Config, H264Encoder, Profile};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub use super::keyframe::{FrameTick, KeyframeClock, KeyframeNeed, KeyframeRequester};

#[derive(Clone, Debug)]
pub struct VideoEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub keyframe_sec: u32,
    pub kind: EncoderKind,
    pub profile: H264Profile,
    pub rate_control: RateControl,
    /// `true` en directo; `false` en grabación local.
    pub real_time: bool,
    /// Grabación a calidad constante (0..1, como VideoToolbox en macOS).
    pub quality: Option<f32>,
}

pub type PacketSink = Box<dyn Fn(MediaPacket) + Send + Sync>;

/// Entre dos intentos de recrear el codificador.
const REBUILD_COOLDOWN: Duration = Duration::from_secs(2);
/// Fallos de la GPU tras los que se pasa a codificar por software.
const HARDWARE_FAILURES: u32 = 2;

pub struct VideoEncoder {
    shared: Arc<Shared>,
    bitrate_kbps: AtomicU32,
    /// Hay que forzar un keyframe en el siguiente fotograma.
    keyframe: AtomicBool,
    encoded: Arc<AtomicU64>,
    /// Calidades de Twitch Enhanced: los keyframes los decide un reloj común
    /// (todas en el mismo fotograma del lienzo), con su intervalo en segundos.
    group: Option<(Arc<KeyframeClock>, u32)>,
    /// pts (ms) del último fotograma enviado; `u64::MAX` antes del primero.
    last_pts: AtomicU64,
}

/// Lo que comparte el codificador con el hilo que lo recrea.
struct Shared {
    encoder: Mutex<Arc<H264Encoder>>,
    config: Mutex<H264Config>,
    sink: Arc<PacketSink>,
    encoded: Arc<AtomicU64>,
    rebuilding: AtomicBool,
    last_rebuild: Mutex<Option<Instant>>,
    failures: AtomicU32,
    /// Fotogramas que se perdieron mientras no había codificador.
    lost: AtomicU64,
    /// Pista de la conexión multipista (0 sin Twitch Enhanced).
    track: u8,
}

/// Paquetes FLV a partir de lo que sale de Media Foundation. Cada codificador
/// nuevo vuelve a mandar su configuración (SPS y PPS).
fn packetizer(sink: Arc<PacketSink>, counter: Arc<AtomicU64>, hevc: bool, track: u8) -> EncodedSink {
    let mut last_config: Option<Vec<u8>> = None;
    Box::new(move |frame: Encoded| {
        let avcc = if hevc { annexb::to_hvcc(&frame.annexb) } else { annexb::to_avcc(&frame.annexb) };
        let ts_ms = (frame.pts / 10_000).max(0) as u32;
        if let Some(config) = avcc.config
            && last_config.as_ref() != Some(&config)
        {
            let mut header = flv::video_sequence_header_track(&config, hevc, track);
            header.ts_ms = ts_ms;
            sink(header);
            last_config = Some(config);
        }
        // Sin configuración todavía, nadie podría decodificarlo.
        if last_config.is_none() || avcc.data.is_empty() {
            return;
        }
        let packet = flv::video_frame_track(avcc.data.len(), frame.keyframe, ts_ms, 0, hevc, track, |body| {
            body.extend_from_slice(&avcc.data);
            true
        });
        if let Some(packet) = packet {
            counter.fetch_add(1, Ordering::Relaxed);
            sink(packet);
        }
    })
}

impl VideoEncoder {
    pub fn new(cfg: &VideoEncoderConfig, sink: PacketSink) -> Result<Self> {
        Self::open(cfg, 0, sink, None)
    }

    /// Una calidad de Twitch Enhanced: pista `track` de la conexión
    /// multipista, con los keyframes de `keyframes` (comunes a todas). La
    /// imagen le llega ya escalada a su tamaño (`_input_size` es el del lienzo).
    pub fn new_in_group(
        cfg: &VideoEncoderConfig,
        track: u8,
        _input_size: (u32, u32),
        sink: PacketSink,
        keyframes: Arc<KeyframeClock>,
    ) -> Result<Self> {
        Self::open(cfg, track, sink, Some((keyframes, cfg.keyframe_sec.clamp(1, 10))))
    }

    fn open(cfg: &VideoEncoderConfig, track: u8, sink: PacketSink, group: Option<(Arc<KeyframeClock>, u32)>) -> Result<Self> {
        let mut h264 = H264Config {
            // NV12 necesita ancho y alto pares.
            width: cfg.width & !1,
            height: cfg.height & !1,
            fps: cfg.fps.max(1),
            bitrate_kbps: cfg.bitrate_kbps,
            // En grupo, los keyframes los fuerza el reloj común: el GOP propio
            // del codificador, más largo, no llega a saltar.
            gop_frames: (cfg.keyframe_sec.max(1) * cfg.fps.max(1) * if group.is_some() { 3 } else { 1 }).max(1),
            hardware: cfg.kind != EncoderKind::H264Software,
            profile: match cfg.profile {
                H264Profile::Baseline => Profile::Baseline,
                H264Profile::Main => Profile::Main,
                H264Profile::High => Profile::High,
            },
            cbr: cfg.real_time && cfg.rate_control == RateControl::Cbr,
            quality: cfg.quality.filter(|_| !cfg.real_time).map(|q| (q.clamp(0.0, 1.0) * 100.0).round() as u32),
            low_latency: cfg.real_time,
            hevc: cfg.kind.is_hevc(),
        };
        let encoded = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(sink);
        let encoder = match H264Encoder::start(&h264, packetizer(sink.clone(), encoded.clone(), h264.hevc, track)) {
            Ok(encoder) => encoder,
            Err(e) if h264.hevc => {
                log::warn!("Sin codificador HEVC en este equipo ({e}): se codifica en H.264");
                h264.hevc = false;
                H264Encoder::start(&h264, packetizer(sink.clone(), encoded.clone(), false, track)).map_err(|e| anyhow!("H.264: {e}"))?
            }
            Err(e) => return Err(anyhow!("H.264: {e}")),
        };
        let shared = Arc::new(Shared {
            encoder: Mutex::new(Arc::new(encoder)),
            config: Mutex::new(h264),
            sink,
            encoded: encoded.clone(),
            rebuilding: AtomicBool::new(false),
            last_rebuild: Mutex::new(None),
            failures: AtomicU32::new(0),
            lost: AtomicU64::new(0),
            track,
        });
        Ok(Self {
            shared,
            bitrate_kbps: AtomicU32::new(cfg.bitrate_kbps),
            keyframe: AtomicBool::new(true),
            encoded,
            group,
            last_pts: AtomicU64::new(u64::MAX),
        })
    }

    fn current(&self) -> Arc<H264Encoder> {
        self.shared.encoder.lock().clone()
    }

    /// `Some(true)` si codifica la GPU.
    pub fn hardware(&self) -> Option<bool> {
        Some(self.current().is_hardware())
    }

    pub fn name(&self) -> String {
        self.current().name().to_owned()
    }

    /// Si codifica en HEVC (puede ser H.264 aunque se pidiera HEVC).
    pub fn is_hevc(&self) -> bool {
        self.shared.config.lock().hevc
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps.load(Ordering::Relaxed)
    }

    pub fn set_bitrate(&self, kbps: u32) -> bool {
        if self.bitrate_kbps.swap(kbps, Ordering::Relaxed) == kbps {
            return false;
        }
        self.shared.config.lock().bitrate_kbps = kbps;
        self.current().set_bitrate(kbps);
        true
    }

    /// Si el codificador falló, lo recrea en otro hilo (como mucho cada
    /// `REBUILD_COOLDOWN`). Tras `HARDWARE_FAILURES` fallos de la GPU, sigue
    /// por software. El siguiente fotograma del nuevo es un keyframe.
    fn rebuild_if_failed(&self) {
        let shared = &self.shared;
        if !self.current().has_failed() || shared.rebuilding.load(Ordering::Acquire) {
            return;
        }
        {
            let mut last = shared.last_rebuild.lock();
            if last.is_some_and(|t| t.elapsed() < REBUILD_COOLDOWN) {
                return;
            }
            *last = Some(Instant::now());
        }
        if shared.rebuilding.swap(true, Ordering::AcqRel) {
            return;
        }
        self.keyframe.store(true, Ordering::Relaxed);
        // El nuevo empieza con keyframe: en grupo, todas las calidades con él.
        if let Some((clock, _)) = &self.group {
            clock.request(KeyframeNeed::Now);
        }
        let shared = shared.clone();
        platform::process::spawn_detached("butake-live-encoder-rebuild", move || {
            let failures = shared.failures.fetch_add(1, Ordering::Relaxed) + 1;
            let mut config = shared.config.lock().clone();
            if config.hardware && failures >= HARDWARE_FAILURES {
                log::warn!("El codificador de vídeo de la GPU falló {failures} veces: se sigue por software");
                config.hardware = false;
                shared.config.lock().hardware = false;
            }
            match H264Encoder::start(&config, packetizer(shared.sink.clone(), shared.encoded.clone(), config.hevc, shared.track)) {
                Ok(encoder) => {
                    log::warn!("Codificador de vídeo recreado ({})", encoder.name());
                    let old = std::mem::replace(&mut *shared.encoder.lock(), Arc::new(encoder));
                    drop(old);
                }
                Err(e) => log::error!("No se pudo recrear el codificador de vídeo: {e}"),
            }
            shared.rebuilding.store(false, Ordering::Release);
        });
    }

    /// Un keyframe en el siguiente fotograma (`Now`) o en el siguiente GOP
    /// (`Recovery`: forzarlo lo pagaría en calidad todo el directo).
    pub fn request(&self, need: KeyframeNeed) {
        match &self.group {
            Some((clock, _)) => clock.request(need),
            None if need == KeyframeNeed::Now => self.keyframe.store(true, Ordering::Relaxed),
            None => {}
        }
    }

    /// Codifica un fotograma NV12 de `pts_ms` (desde que empezó la sesión).
    pub fn encode_nv12(&self, nv12: Vec<u8>, pts_ms: u64, duration_ms: u64) -> bool {
        self.encode_nv12_at(nv12, pts_ms, duration_ms, None)
    }

    /// Como `encode_nv12`, en el tick `tick` del lienzo: en grupo (Twitch
    /// Enhanced), el reloj común decide si lleva keyframe.
    pub fn encode_nv12_at(&self, nv12: Vec<u8>, pts_ms: u64, duration_ms: u64, tick: Option<FrameTick>) -> bool {
        self.rebuild_if_failed();
        let encoder = self.current();
        // Se decide aunque se pierda el fotograma: el reloj es común.
        let scheduled = match (&self.group, tick) {
            (Some((clock, sec)), Some(tick)) => clock.decide(tick, *sec),
            _ => false,
        };
        if encoder.has_failed() {
            self.shared.lost.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        // Al pasar de una lectura a otra (con y sin alerta) puede llegar un
        // fotograma más antiguo que el último: repetir o retroceder el pts rompe
        // el FLV y el MP4.
        let last = self.last_pts.load(Ordering::Relaxed);
        if last != u64::MAX && pts_ms <= last {
            return false;
        }
        let keyframe = self.keyframe.swap(false, Ordering::Relaxed) || scheduled;
        let accepted = encoder.submit(nv12, pts_ms as i64 * 10_000, duration_ms.max(1) as i64 * 10_000, keyframe);
        if accepted {
            self.last_pts.store(pts_ms, Ordering::Relaxed);
        } else if keyframe {
            match &self.group {
                // En grupo, un keyframe que se pierde se pide a todas las calidades:
                // si sólo lo repitiera ésta, caería en otro fotograma que las demás.
                Some((clock, _)) => clock.request(KeyframeNeed::Now),
                None => self.keyframe.store(true, Ordering::Relaxed),
            }
        }
        accepted
    }

    /// Codifica lo pendiente y lo entrega antes de volver; después no acepta más.
    pub fn finish(&self) {
        self.current().finish();
    }

    /// Un búfer para el siguiente fotograma NV12 (reutilizado si hay).
    pub fn spare_buffer(&self) -> Vec<u8> {
        self.current().spare_buffer()
    }

    /// Falló y no se pudo recrear (lo intenta cada `REBUILD_COOLDOWN`).
    pub fn has_failed(&self) -> bool {
        self.current().has_failed()
    }

    pub fn frames_encoded(&self) -> u64 {
        self.encoded.load(Ordering::Relaxed)
    }

    pub fn frames_failed(&self) -> u64 {
        self.current().dropped() + self.shared.lost.load(Ordering::Relaxed)
    }
}
