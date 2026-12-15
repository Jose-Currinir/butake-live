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
