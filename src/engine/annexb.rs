//! H.264 en formato Annex B (con códigos de inicio, como lo da Media
//! Foundation) a AVCC (con prefijos de longitud, como lo piden FLV y MP4), y el
//! AVCDecoderConfigurationRecord de sus SPS y PPS.

/// Cada NAL unit, sin su código de inicio (`00 00 01` o `00 00 00 01`).
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let end = starts.get(n + 1).map_or(data.len(), |&next| next - 3);
            // Quita los ceros finales (el 4.º byte del código de inicio siguiente).
            let mut nal = &data[start..end.max(start)];
            while let [rest @ .., 0] = nal {
                nal = rest;
            }
            nal
        })
        .filter(|nal| !nal.is_empty())
        .collect()
}

const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;

/// Un fotograma en AVCC y, si traía SPS y PPS, su configuración.
#[derive(Debug, Default, PartialEq)]
pub struct AvccFrame {
    pub data: Vec<u8>,
    pub config: Option<Vec<u8>>,
}

/// Pasa `annexb` a AVCC. Los SPS, PPS y delimitadores de unidad de acceso no
/// van en el fotograma: los SPS y PPS van en la configuración.
pub fn to_avcc(annexb: &[u8]) -> AvccFrame {
    let (mut sps, mut pps) = (None, None);
    let mut data = Vec::with_capacity(annexb.len() + 16);
    for nal in nal_units(annexb) {
        match nal[0] & 0x1f {
            NAL_SPS => sps = Some(nal),
            NAL_PPS => pps = Some(nal),
            NAL_AUD => {}
            _ => {
                data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                data.extend_from_slice(nal);
            }
        }
    }
    let config = match (sps, pps) {
        (Some(sps), Some(pps)) => avc_config(sps, pps),
        _ => None,
    };
    AvccFrame { data, config }
}

/// AVCDecoderConfigurationRecord (ISO 14496-15) con un SPS y un PPS.
pub fn avc_config(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 4 || sps.len() > 0xffff || pps.len() > 0xffff {
        return None;
    }
    let mut out = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1);
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    Some(out)
}

// ---------- HEVC ----------

const HEVC_VPS: u8 = 32;
const HEVC_SPS: u8 = 33;
const HEVC_PPS: u8 = 34;
const HEVC_AUD: u8 = 35;

fn hevc_type(nal: &[u8]) -> u8 {
    (nal[0] >> 1) & 0x3f
}

/// Como `to_avcc`, para HEVC: los VPS, SPS y PPS van a la configuración
/// (HEVCDecoderConfigurationRecord) y no al fotograma.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn to_hvcc(annexb: &[u8]) -> AvccFrame {
    let (mut vps, mut sps, mut pps) = (None, None, None);
    let mut data = Vec::with_capacity(annexb.len() + 16);
    for nal in nal_units(annexb).into_iter().filter(|n| n.len() >= 2) {
        match hevc_type(nal) {
            HEVC_VPS => vps = Some(nal),
            HEVC_SPS => sps = Some(nal),
            HEVC_PPS => pps = Some(nal),
            HEVC_AUD => {}
            _ => {
                data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                data.extend_from_slice(nal);
            }
        }
    }
    let config = match (vps, sps, pps) {
        (Some(vps), Some(sps), Some(pps)) => hevc_config(vps, sps, pps),
        _ => None,
    };
    AvccFrame { data, config }
}

/// Lector de bits de una RBSP (sin los bytes de prevención `00 00 03`).
struct Bits {
    data: Vec<u8>,
    pos: usize,
}

impl Bits {
    fn new(nal_payload: &[u8]) -> Self {
        let mut data = Vec::with_capacity(nal_payload.len());
        let mut zeros = 0;
        for &b in nal_payload {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            data.push(b);
        }
        Self { data, pos: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let bit = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(u32::from(bit))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0u32, |acc, _| Some((acc << 1) | self.bit()?))
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.pos += n;
        (self.pos <= self.data.len() * 8).then_some(())
    }

    /// Exp-Golomb sin signo.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
}

/// HEVCDecoderConfigurationRecord (ISO 14496-15, 8.3.3) con un VPS, un SPS y
/// un PPS. Perfil, nivel, croma y profundidad salen del SPS.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn hevc_config(vps: &[u8], sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if [vps, sps, pps].iter().any(|n| n.len() < 3 || n.len() > 0xffff) {
        return None;
    }
    // Tras la cabecera NAL (2 bytes): vps_id(4) max_sub_layers_minus1(3) nesting(1).
    let mut r = Bits::new(&sps[2..]);
    r.skip(4)?;
    let sub_layers = r.bits(3)?;
    let nested = r.bit()?;
    // profile_tier_level general: 12 bytes alineados (perfil, compatibilidad,
    // restricciones y nivel), que el registro copia tal cual.
    let start = r.pos / 8;
    let general = r.data.get(start..start + 12)?.to_vec();
    r.skip(96)?;
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((r.bit()?, r.bit()?));
    }
    if sub_layers > 0 {
        r.skip(2 * (8 - sub_layers as usize))?;
    }
    for (profile, level) in present {
        r.skip(if profile == 1 { 88 } else { 0 } + if level == 1 { 8 } else { 0 })?;
    }
    r.ue()?; // sps_seq_parameter_set_id
    let chroma = r.ue()?;
    if chroma == 3 {
        r.bit()?;
    }
    r.ue()?;
    r.ue()?; // ancho y alto
    if r.bit()? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    let (luma, chroma_depth) = (r.ue()?, r.ue()?);
    if chroma > 3 || luma > 7 || chroma_depth > 7 {
        return None;
    }
    let mut out = vec![1];
    out.extend_from_slice(&general);
    out.extend_from_slice(&0xf000u16.to_be_bytes()); // min_spatial_segmentation_idc = 0
    out.push(0xfc); // parallelismType = 0
    out.push(0xfc | chroma as u8);
    out.push(0xf8 | luma as u8);
    out.push(0xf8 | chroma_depth as u8);
    out.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    // constantFrameRate 0, capas temporales, anidado y longitudes de 4 bytes.
    out.push((((sub_layers + 1) as u8 & 7) << 3) | ((nested as u8) << 2) | 3);
    out.push(3);
    for (kind, nal) in [(HEVC_VPS, vps), (HEVC_SPS, sps), (HEVC_PPS, pps)] {
        out.push(0x80 | kind);
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        out.extend_from_slice(nal);
    }
    Some(out)
}

/// Los VPS, SPS y PPS de un HEVCDecoderConfigurationRecord (para pruebas).
#[cfg(test)]
pub fn hvcc_parameter_sets(config: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let Some(&arrays) = config.get(22) else { return out };
    let mut at = 23;
    for _ in 0..arrays {
        let Some(count) = config.get(at + 1..at + 3) else { break };
        let count = u16::from_be_bytes([count[0], count[1]]);
        at += 3;
        for _ in 0..count {
            let Some(len) = config.get(at..at + 2) else { return out };
            let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
            let Some(nal) = config.get(at + 2..at + 2 + len) else { return out };
            out.push(nal.to_vec());
            at += 2 + len;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: [u8; 5] = [0x67, 0x64, 0x00, 0x28, 0xac];
    const PPS: [u8; 3] = [0x68, 0xee, 0x3c];

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let data = [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x65, 1, 2, 0, 0, 0, 1, 0x41, 3];
        assert_eq!(nal_units(&data), vec![&[0x09, 0xf0][..], &[0x65, 1, 2][..], &[0x41, 3][..]]);
    }

    #[test]
    fn keyframe_moves_parameter_sets_to_the_config() {
        let mut data = vec![0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1];
        data.extend_from_slice(&SPS);
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(&PPS);
        data.extend_from_slice(&[0, 0, 1, 0x65, 0xaa, 0xbb]);
        let frame = to_avcc(&data);
        assert_eq!(frame.data, vec![0, 0, 0, 3, 0x65, 0xaa, 0xbb]);
        let config = frame.config.expect("config");
        assert_eq!(&config[..6], &[1, 0x64, 0x00, 0x28, 0xff, 0xe1]);
        assert_eq!(&config[6..8], &[0, 5]);
        assert_eq!(&config[8..13], &SPS);
        assert_eq!(&config[13..16], &[1, 0, 3]);
        assert_eq!(&config[16..], &PPS);
    }

    #[test]
    fn inter_frame_has_no_config() {
        let frame = to_avcc(&[0, 0, 0, 1, 0x41, 9, 8]);
        assert_eq!(frame, AvccFrame { data: vec![0, 0, 0, 3, 0x41, 9, 8], config: None });
    }
}
