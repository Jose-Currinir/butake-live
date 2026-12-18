//! AV1 Main 8-bit 4:2:0, the output requested for our NV12 input.
//! Media Foundation supplies low-overhead OBUs, one temporal unit per sample.
//! Preserve the size fields and strip temporal delimiters for the MP4 samples.
use super::flv::{MediaPacket, PacketKind};

#[derive(Default)]
pub(super) struct Packetizer {
    config: Vec<u8>,
    sent: bool,
}

impl Packetizer {
    pub fn init(&mut self, data: &[u8]) {
        if data.first() == Some(&0x81) && data.len() >= 4 {
            self.config = data.to_vec();
        } else if let Some(unit) = parse(data) {
            self.config = unit.config.unwrap_or_default();
        }
    }

    pub fn emit(
        &mut self,
        data: &[u8],
        ts_ms: u32,
        clean: bool,
        mut send: impl FnMut(MediaPacket),
    ) -> Option<()> {
        let unit = parse(data)?;
        if let Some(config) = unit.config
            && config != self.config
        {
            self.config = config;
            self.sent = false;
        }
        if !unit.has_frame {
            return Some(());
        }
        let key = clean || unit.key;
        if !self.sent {
            if self.config.is_empty() || !key {
                return None;
            }
            let mut header = packet_buffer(self.config.len());
            header.extend_from_slice(&self.config);
            send(packet(header, ts_ms, true, true));
            self.sent = true;
        }
        send(packet(unit.body, ts_ms, key, false));
        Some(())
    }
}

// Reserve the Enhanced RTMP prefix before appending OBUs. The resulting
// allocation passes straight to Bytes, even for large keyframes.
fn packet_buffer(len: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(5 + len);
    data.extend_from_slice(b"\0av01");
    data
}

fn packet(mut data: Vec<u8>, ts_ms: u32, keyframe: bool, header: bool) -> MediaPacket {
    data[0] = 0x80 | if keyframe { 0x10 } else { 0x20 } | u8::from(!header);
    MediaPacket {
        kind: PacketKind::Video,
        data: data.into(),
        ts_ms,
        keyframe,
        header,
        track: 0,
    }
}

#[derive(Default)]
struct Unit {
    config: Option<Vec<u8>>,
    body: Vec<u8>,
    has_frame: bool,
    key: bool,
}

fn parse(mut bytes: &[u8]) -> Option<Unit> {
    let mut unit = Unit {
        body: packet_buffer(bytes.len()),
        ..Default::default()
    };
    while !bytes.is_empty() {
        let header = bytes[0];
        if header & 0x81 != 0 {
            return None;
        }
        let kind = (header >> 3) & 15;
        let start = 1 + usize::from(header & 4 != 0);
        let mut pos = start;
        let sized = header & 2 != 0;
        let size = if sized {
            let mut n = 0usize;
            loop {
                if pos - start == 8 {
                    return None;
                }
                let byte = *bytes.get(pos)?;
                n |= usize::from(byte & 127).checked_shl(((pos - start) * 7) as u32)?;
                pos += 1;
                if byte < 128 {
                    break n;
                }
            }
        } else {
            bytes.len().checked_sub(pos)?
        };
        let end = pos.checked_add(size)?;
        let payload = bytes.get(pos..end)?;
        if kind != 2 && kind != 15 {
            let offset = unit.body.len();
            if sized {
                unit.body.extend_from_slice(&bytes[..end]);
            } else {
                unit.body.push(header | 2);
                unit.body.extend_from_slice(&bytes[1..start]);
                let mut n = size;
                while n >= 128 {
                    unit.body.push(n as u8 | 128);
                    n >>= 7;
                }
                unit.body.push(n as u8);
                unit.body.extend_from_slice(payload);
            }
            if kind == 1 {
                let mut config = configuration(payload)?.to_vec();
                config.extend_from_slice(&unit.body[offset..]);
                unit.config = Some(config);
            } else if matches!(kind, 3 | 6) {
                // show_existing_frame = 0, frame_type = KEY_FRAME.
                unit.key |= *payload.first()? & 0xe0 == 0;
                unit.has_frame = true;
            }
        }
        bytes = &bytes[end..];
    }
    Some(unit)
}

/// Build the av1C fixed fields from operating point zero. Only Main profile
/// video is requested, never reduced still-picture headers or 10-bit input.
fn configuration(data: &[u8]) -> Option<[u8; 4]> {
    let mut at = 0usize;
    let mut read = |n: usize| -> Option<u32> {
        let mut value = 0;
        for _ in 0..n {
            value = (value << 1) | u32::from((*data.get(at / 8)? >> (7 - at % 8)) & 1);
            at += 1;
        }
        Some(value)
    };
    if read(5)? != 0 {
        return None;
    }
    if read(1)? != 0 {
        read(32)?;
        read(32)?;
        if read(1)? != 0 {
            let mut zeros = 0;
            while read(1)? == 0 {
                zeros += 1;
                if zeros > 31 {
                    return None;
                }
            }
            read(zeros)?;
        }
        if read(1)? != 0 {
            read(5 + 32 + 5 + 5)?;
        }
    }
    read(1 + 5 + 12)?;
    let level = read(5)? as u8;
    let tier = if level > 7 { read(1)? as u8 } else { 0 };
    Some([0x81, level, (tier << 7) | 0x0c, 0])
}

#[cfg(test)]
pub(super) const BLUE: &[u8] = &[
    0x12, 0, 0x0a, 0x0a, 0, 0, 0, 2, 0xaf, 0xff, 0x9b, 0x5f, 0x20, 8, 0x32, 0x14, 0x10, 0, 0xc0, 0,
    0, 2, 0x80, 0, 0, 0x0a, 5, 0x76, 0xa4, 0xd6, 0x2f, 0x1f, 0xfa, 0x1e, 0x3c, 0xd8,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libaom_sequence_header_and_frame() {
        let mut out = Vec::new();
        let mut p = Packetizer::default();
        p.init(&BLUE[2..14]);
        p.emit(BLUE, 20, false, |packet| out.push(packet)).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(&out[0].data[..9], b"\x90av01\x81\x00\x0c\x00");
        assert_eq!(&out[0].data[9..], &BLUE[2..14]);
        assert_eq!(&out[1].data[..5], b"\x91av01");
        assert_eq!(&out[1].data[5..], &BLUE[2..]);
        p.emit(&[0x32, 1, 0x30], 60, false, |packet| out.push(packet))
            .unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(&out[2].data[..5], b"\xa1av01");
        assert!(!out[2].keyframe);
    }

    #[test]
    fn truncated_units_are_rejected() {
        for bytes in [
            &[0x32, 0x80][..],
            &[0x32, 5, 0],
            &[0x0a, 1, 0],
            &[0x32, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ] {
            assert!(parse(bytes).is_none());
        }
    }
}
