//! Recognises AV1 frames from their headers, using the sequence header of a
//! healthy file made by the same encoder.
use super::video::Unit;

#[derive(Debug, Clone)]
pub struct Config {
    /// The whole sequence header unit, as it is written before every key frame.
    sequence: Vec<u8>,
}

const SEQUENCE: u8 = 1;

/// Type, header length and payload length of the unit at the start of `data`.
fn split(data: &[u8]) -> Option<(u8, usize, usize)> {
    let first = *data.first()?;
    // Forbidden and reserved bits clear, no scalability, and a size that
    // follows: MP4 recorders write it on every unit.
    if first & 0x87 != 0x02 {
        return None;
    }
    let mut len = 0u64;
    for i in 0..8 {
        let byte = *data.get(1 + i)?;
        len |= ((byte & 0x7f) as u64) << (7 * i);
        if byte & 0x80 == 0 {
            return (len < 16 << 20).then_some((first >> 3, 2 + i, len as usize));
        }
    }
    None
}

impl Config {
    /// From the first frame of a healthy file. Its av1C box has a sequence
    /// header too, but encoders do not always store the one they then write.
    pub fn parse(mut frame: &[u8]) -> Option<Config> {
        loop {
            let (kind, header, len) = split(frame)?;
            if kind == SEQUENCE {
                let sequence = frame.get(..header + len)?.to_vec();
                let still = sequence.get(header)? & 0x08 != 0; // has other frame headers
                return (!still).then_some(Config { sequence });
            }
            frame = frame.get(header + len..)?;
        }
    }

    pub fn starts_sequence(&self, data: &[u8]) -> bool {
        data.starts_with(&self.sequence)
    }

    pub fn unit(&self, head: &[u8]) -> Option<(Unit, u32)> {
        let (kind, header, len) = split(head)?;
        let first = head.get(header).copied().unwrap_or(0);
        let unit = match kind {
            SEQUENCE if self.starts_sequence(head) => Unit::Prefix,
            2 if len == 0 => Unit::Prefix,
            3 if first & 0x80 != 0 && (1..=16).contains(&len) => {
                Unit::Slice { first: true, key: false, reference: false, order: 0 } // shows an earlier picture
            }
            3 | 6 if first & 0x80 == 0 && len > 1 => {
                if first & 0x10 != 0 {
                    Unit::Slice { first: true, key: first & 0x60 == 0, reference: false, order: 0 }
                } else {
                    Unit::Hidden
                }
            }
            4 | 7 if len > 0 => Unit::Suffix,
            5 if len > 1 && (1..=5).contains(&first) => Unit::Prefix,
            15 => Unit::Suffix,
            _ => return None,
        };
        Some((unit, (header + len) as u32))
    }
}
