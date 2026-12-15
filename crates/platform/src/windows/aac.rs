//! Codificador AAC-LC en Windows.
//!
//! TODO(windows): implementarlo con el codificador AAC de Media Foundation
//! (`CLSID_AACMFTEncoder`, entrada PCM float 48 kHz, salida
//! `MFAudioFormat_AAC` con `MF_MT_AAC_PAYLOAD_TYPE = 0`, paquetes crudos). Hasta
//! entonces `new` falla y el motor de Windows no emite audio.

/// Error equivalente a `kAudioConverterErr_FormatNotSupported` en macOS.
const NOT_IMPLEMENTED: i32 = -1;

pub struct AacEncoder {
    frames_per_packet: u32,
    channels: u32,
}

impl AacEncoder {
    pub fn new(
        sample_rate: u32,
        output_rate: u32,
        channels: u32,
        frames_per_packet: u32,
        _bitrate_bps: u32,
    ) -> Result<Self, i32> {
        if !(8_000..=384_000).contains(&sample_rate)
            || !(8_000..=96_000).contains(&output_rate)
            || !(1..=8).contains(&channels)
            || !(1..=4096).contains(&frames_per_packet)
        {
            return Err(-50);
        }
        let _ = Self { frames_per_packet, channels };
        Err(NOT_IMPLEMENTED)
    }

    pub fn leading_frames(&self) -> u32 {
        0
    }

    pub fn encode(&mut self, pcm: &[f32]) -> Result<Option<&[u8]>, i32> {
        let samples = (self.frames_per_packet as usize).saturating_mul(self.channels as usize);
        if pcm.len() != samples {
            return Err(-50);
        }
        Err(NOT_IMPLEMENTED)
    }

    pub fn reset(&mut self) {}
}
