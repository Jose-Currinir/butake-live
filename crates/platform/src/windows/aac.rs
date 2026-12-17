//! Codificador AAC-LC en Windows, con el MFT de Media Foundation
//! (`CLSID_AACMFTEncoder`, incluido en Windows desde 7).
//!
//! Misma API que el `AacEncoder` de macOS: bloques de `frames_per_packet`
//! frames float intercalados y paquetes AAC crudos (sin cabecera ADTS), los que
//! van en FLV y MP4.
//!
//! Límites del codificador de Microsoft: entrada PCM de 16 bits, 44,1 o 48 kHz,
//! 1, 2 o 6 canales, y 96, 128, 160 o 192 kbps (se usa el más cercano). Si la
//! frecuencia de salida es menor que la de entrada (destinos a 44,1 kHz) se
//! remuestrea aquí con interpolación lineal.
//!
//! Errores: los `HRESULT` de Media Foundation, o -50 (como `paramErr` en
//! macOS) para argumentos no válidos.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use windows::Win32::Media::MediaFoundation::{
    AACMFTEncoder, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_VERSION, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Audio, MFSTARTUP_LITE, MFStartup,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

const PARAM_ERR: i32 = -50;
/// Bitrates que admite el codificador de Microsoft, en bytes por segundo.
const BYTE_RATES: [u32; 4] = [12_000, 16_000, 20_000, 24_000];

pub struct AacEncoder {
    mft: IMFTransform,
    frames_per_packet: u32,
    channels: u32,
    output_rate: u32,
    resampler: Option<Resampler>,
    /// PCM de 16 bits listo para el codificador (reutilizado).
    pcm: Vec<i16>,
    /// Tamaño del búfer de salida que pide el MFT.
    out_size: u32,
    /// Paquetes ya codificados que aún no se han devuelto.
    queue: VecDeque<Vec<u8>>,
    /// El paquete devuelto por la última llamada a `encode`.
    last: Vec<u8>,
    /// Posición en unidades de 100 ns del siguiente bloque de entrada.
    time: i64,
}

// SAFETY: el MFT de AAC es «Both» (vale en cualquier apartamento) y sólo lo usa
// el hilo que tiene el `AacEncoder`; `&mut self` impide usos simultáneos.
unsafe impl Send for AacEncoder {}

pub(crate) fn startup() -> Result<(), i32> {
    static STARTED: OnceLock<Result<(), i32>> = OnceLock::new();
    *STARTED.get_or_init(|| {
        super::capture::com_init();
        // SAFETY: versión de la cabecera con la que se compiló; no se llama a
        // MFShutdown: Media Foundation queda iniciado lo que dura el proceso.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|e| e.code().0)
    })
}

fn hr(e: windows::core::Error) -> i32 {
    e.code().0
}

impl AacEncoder {
    pub fn new(
        sample_rate: u32,
        output_rate: u32,
        channels: u32,
        frames_per_packet: u32,
        bitrate_bps: u32,
    ) -> Result<Self, i32> {
        if !(8_000..=384_000).contains(&sample_rate)
            || !matches!(output_rate, 44_100 | 48_000)
            || output_rate > sample_rate
            || !matches!(channels, 1 | 2 | 6)
            || !(1..=4096).contains(&frames_per_packet)
        {
            return Err(PARAM_ERR);
        }
        startup()?;
        let byte_rate = *BYTE_RATES.iter().min_by_key(|r| r.abs_diff(bitrate_bps / 8)).unwrap_or(&16_000);
        // SAFETY: objetos COM recién creados en este hilo; los tipos de medio
        // sólo se leen durante SetInputType/SetOutputType.
        let (mft, out_size) = unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER).map_err(hr)?;

            let input = MFCreateMediaType().map_err(hr)?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(hr)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(hr)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(hr)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, output_rate).map_err(hr)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).map_err(hr)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2).map_err(hr)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, output_rate * channels * 2).map_err(hr)?;

            let output = MFCreateMediaType().map_err(hr)?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(hr)?;
            output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).map_err(hr)?;
            output.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(hr)?;
            output.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, output_rate).map_err(hr)?;
            output.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels).map_err(hr)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, byte_rate).map_err(hr)?;
            // 0: AAC crudo, sin ADTS. 0x29: AAC-LC, nivel 2.
            output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(hr)?;
            output.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29).map_err(hr)?;

            // El codificador de Microsoft pide la entrada antes que la salida.
            mft.SetInputType(0, &input, 0).map_err(hr)?;
            mft.SetOutputType(0, &output, 0).map_err(hr)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(hr)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(hr)?;
            let info = mft.GetOutputStreamInfo(0).map_err(hr)?;
            (mft, info.cbSize.max(8192))
        };
        Ok(Self {
            mft,
            frames_per_packet,
            channels,
            output_rate,
            resampler: (output_rate != sample_rate).then(|| Resampler::new(sample_rate, output_rate, channels as usize)),
            pcm: Vec::new(),
            out_size,
            queue: VecDeque::new(),
            last: Vec::new(),
            time: 0,
        })
    }

    /// Frames de retardo del codificador.
    ///
    /// TODO(windows): medir el del codificador de Microsoft en un Windows real
    /// (el primer paquete que sale y su marca de tiempo lo dicen). Mientras
    /// tanto se supone un paquete (1024 frames), lo habitual en AAC-LC; en
    /// macOS lo da AudioToolbox (`leadingFrames`).
    pub fn leading_frames(&self) -> u32 {
        1024
    }

    /// Codifica exactamente un bloque (`frames_per_packet` frames intercalados).
    /// Devuelve un paquete AAC crudo, o `None` si el codificador aún lo retiene.
    pub fn encode(&mut self, pcm: &[f32]) -> Result<Option<&[u8]>, i32> {
        let samples = (self.frames_per_packet as usize).saturating_mul(self.channels as usize);
        if pcm.len() != samples {
            return Err(PARAM_ERR);
        }
        super::capture::com_init();
        self.pcm.clear();
        match &mut self.resampler {
            Some(resampler) => resampler.process(pcm, &mut self.pcm),
            None => self.pcm.extend(pcm.iter().map(|&s| to_i16(s))),
        }
        if !self.pcm.is_empty() {
            self.feed()?;
            self.drain()?;
        }
        match self.queue.pop_front() {
            Some(packet) => {
                self.last = packet;
                Ok(Some(&self.last))
            }
            None => Ok(None),
        }
    }

    /// Descarta lo que el codificador tenga a medias (tras una pausa o un corte).
    pub fn reset(&mut self) {
        // SAFETY: MFT válido; vaciarlo no necesita argumentos.
        let _ = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
        self.queue.clear();
        self.time = 0;
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
    }

    fn feed(&mut self) -> Result<(), i32> {
        let bytes = self.pcm.len() * 2;
        let frames = (self.pcm.len() / self.channels as usize) as i64;
        let duration = frames * 10_000_000 / i64::from(self.output_rate);
        // SAFETY: el búfer tiene `bytes` de capacidad y se escribe entre Lock y
        // Unlock; `self.pcm` tiene exactamente `bytes` bytes.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32).map_err(hr)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None).map_err(hr)?;
            std::ptr::copy_nonoverlapping(self.pcm.as_ptr().cast::<u8>(), data, bytes);
            buffer.Unlock().map_err(hr)?;
            buffer.SetCurrentLength(bytes as u32).map_err(hr)?;
            let sample = MFCreateSample().map_err(hr)?;
            sample.AddBuffer(&buffer).map_err(hr)?;
            sample.SetSampleTime(self.time).map_err(hr)?;
            sample.SetSampleDuration(duration).map_err(hr)?;
            self.mft.ProcessInput(0, &sample, 0).map_err(hr)?;
        }
        self.time += duration;
        Ok(())
    }

    /// Recoge todos los paquetes que el codificador tenga listos.
    fn drain(&mut self) -> Result<(), i32> {
        loop {
            // SAFETY: el MFT no da sus propias muestras: se le pasa una con un
            // búfer de `out_size` bytes (lo que pide GetOutputStreamInfo). Los
            // campos ManuallyDrop se sueltan siempre antes de salir.
            unsafe {
                let sample: IMFSample = MFCreateSample().map_err(hr)?;
                let buffer = MFCreateMemoryBuffer(self.out_size).map_err(hr)?;
                sample.AddBuffer(&buffer).map_err(hr)?;
                let mut out = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(Some(sample)),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let result = self.mft.ProcessOutput(0, &mut out, &mut status);
                let sample = ManuallyDrop::take(&mut out[0].pSample);
                drop(ManuallyDrop::take(&mut out[0].pEvents));
                match result {
                    Ok(()) => {
                        if let Some(sample) = sample {
                            let packet = sample.ConvertToContiguousBuffer().map_err(hr)?;
                            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
                            packet.Lock(&mut data, None, Some(&mut len)).map_err(hr)?;
                            let bytes = std::slice::from_raw_parts(data, len as usize).to_vec();
                            packet.Unlock().map_err(hr)?;
                            if !bytes.is_empty() {
                                self.queue.push_back(bytes);
                            }
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(hr(e)),
                }
            }
        }
    }
}

fn to_i16(sample: f32) -> i16 {
    if sample.is_finite() { (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16 } else { 0 }
}

/// Remuestreo lineal hacia una frecuencia menor (48 → 44,1 kHz).
struct Resampler {
    /// Frames de entrada por frame de salida.
    step: f64,
    /// Posición del siguiente frame de salida, en frames de entrada; -1 es el
    /// último frame del bloque anterior.
    pos: f64,
    previous: Vec<f32>,
    channels: usize,
}

impl Resampler {
    fn new(input_rate: u32, output_rate: u32, channels: usize) -> Self {
        Self { step: f64::from(input_rate) / f64::from(output_rate), pos: 0.0, previous: vec![0.0; channels], channels }
    }

    fn reset(&mut self) {
        self.pos = 0.0;
        self.previous.iter_mut().for_each(|s| *s = 0.0);
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<i16>) {
        let ch = self.channels;
        let frames = input.len() / ch;
        if frames == 0 {
            return;
        }
        let at = |i: isize, c: usize| if i < 0 { self.previous[c] } else { input[i as usize * ch + c] };
        while self.pos < (frames - 1) as f64 {
            let i = self.pos.floor() as isize;
            let frac = (self.pos - i as f64) as f32;
            for c in 0..ch {
                let (a, b) = (at(i, c), at(i + 1, c));
                out.push(to_i16(a + (b - a) * frac));
            }
            self.pos += self.step;
        }
        self.pos -= frames as f64;
        self.previous.copy_from_slice(&input[(frames - 1) * ch..frames * ch]);
    }
}
