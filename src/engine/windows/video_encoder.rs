//! Codificador de vídeo en Windows: H.264 con Media Foundation
//! (`platform::h264`), por la GPU si se puede y si no por software.
//!
//! Recibe NV12 en memoria (el compositor lo convierte en la GPU) y entrega
//! paquetes FLV como el de macOS. Sin fotogramas B (DTS = PTS).
//!
//! TODO(windows): HEVC (hvcC a partir de VPS, SPS y PPS); entrada NV12 en
//! texturas D3D11 con `IMFDXGIDeviceManager`, sin pasar por la memoria.

use super::annexb;
use super::flv::{self, MediaPacket};
use crate::config::{EncoderKind, H264Profile, RateControl};
use anyhow::{Result, anyhow};
use platform::h264::{Encoded, H264Config, H264Encoder, Profile};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub use super::keyframe::{KeyframeNeed, KeyframeRequester};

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
}

pub type PacketSink = Box<dyn Fn(MediaPacket) + Send + Sync>;

pub struct VideoEncoder {
    encoder: H264Encoder,
    bitrate_kbps: AtomicU32,
    /// Hay que forzar un keyframe en el siguiente fotograma.
    keyframe: AtomicBool,
    encoded: Arc<AtomicU64>,
}

impl VideoEncoder {
    pub fn new(cfg: &VideoEncoderConfig, sink: PacketSink) -> Result<Self> {
        if cfg.kind.is_hevc() {
            log::warn!("HEVC todavía no está disponible en Windows: se codifica en H.264");
        }
        let h264 = H264Config {
            // NV12 necesita ancho y alto pares.
            width: cfg.width & !1,
            height: cfg.height & !1,
            fps: cfg.fps.max(1),
            bitrate_kbps: cfg.bitrate_kbps,
            gop_frames: (cfg.keyframe_sec.max(1) * cfg.fps.max(1)).max(1),
            hardware: cfg.kind != EncoderKind::H264Software,
            profile: match cfg.profile {
                H264Profile::Baseline => Profile::Baseline,
                H264Profile::Main => Profile::Main,
                H264Profile::High => Profile::High,
            },
            cbr: cfg.real_time && cfg.rate_control == RateControl::Cbr,
        };
        let encoded = Arc::new(AtomicU64::new(0));
        let counter = encoded.clone();
        let mut last_config: Option<Vec<u8>> = None;
        let on_frame = Box::new(move |frame: Encoded| {
            let avcc = annexb::to_avcc(&frame.annexb);
            let ts_ms = (frame.pts / 10_000).max(0) as u32;
            if let Some(config) = avcc.config
                && last_config.as_ref() != Some(&config)
            {
                let mut header = flv::video_sequence_header_track(&config, false, 0);
                header.ts_ms = ts_ms;
                sink(header);
                last_config = Some(config);
            }
            // Sin configuración todavía, nadie podría decodificarlo.
            if last_config.is_none() || avcc.data.is_empty() {
                return;
            }
            let packet = flv::video_frame_track(avcc.data.len(), frame.keyframe, ts_ms, 0, false, 0, |body| {
                body.extend_from_slice(&avcc.data);
                true
            });
            if let Some(packet) = packet {
                counter.fetch_add(1, Ordering::Relaxed);
                sink(packet);
            }
        });
        let encoder = H264Encoder::start(&h264, on_frame).map_err(|e| anyhow!("H.264: {e}"))?;
        Ok(Self { encoder, bitrate_kbps: AtomicU32::new(cfg.bitrate_kbps), keyframe: AtomicBool::new(true), encoded })
    }

    /// `Some(true)` si codifica la GPU.
    pub fn hardware(&self) -> Option<bool> {
        Some(self.encoder.is_hardware())
    }

    pub fn name(&self) -> &str {
        self.encoder.name()
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps.load(Ordering::Relaxed)
    }

    pub fn set_bitrate(&self, kbps: u32) -> bool {
        if self.bitrate_kbps.swap(kbps, Ordering::Relaxed) == kbps {
            return false;
        }
        self.encoder.set_bitrate(kbps);
        true
    }

    /// Un keyframe en el siguiente fotograma (`Now`) o en el siguiente GOP
    /// (`Recovery`: forzarlo lo pagaría en calidad todo el directo).
    pub fn request(&self, need: KeyframeNeed) {
        if need == KeyframeNeed::Now {
            self.keyframe.store(true, Ordering::Relaxed);
        }
    }

    /// Codifica un fotograma NV12 de `pts_ms` (desde que empezó la sesión).
    pub fn encode_nv12(&self, nv12: Vec<u8>, pts_ms: u64, duration_ms: u64) -> bool {
        let keyframe = self.keyframe.swap(false, Ordering::Relaxed);
        let accepted = self.encoder.submit(nv12, pts_ms as i64 * 10_000, duration_ms.max(1) as i64 * 10_000, keyframe);
        if !accepted && keyframe {
            self.keyframe.store(true, Ordering::Relaxed);
        }
        accepted
    }

    pub fn has_failed(&self) -> bool {
        self.encoder.has_failed()
    }

    pub fn frames_encoded(&self) -> u64 {
        self.encoded.load(Ordering::Relaxed)
    }

    pub fn frames_failed(&self) -> u64 {
        self.encoder.dropped()
    }
}
