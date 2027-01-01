//! Recognises H.264 frames from their headers, using the settings (SPS/PPS)
//! of a healthy file made by the same encoder.
use super::bits::Bits;

#[derive(Debug, Clone)]
pub struct Config {
    sps: Vec<u8>,
    pps_ids: Vec<u32>,
    macroblocks: u32,
    separate_planes: bool,
    frame_num_bits: usize,
    /// Bits of the display-order counter, or None when frames are stored in display order.
    order_bits: Option<usize>,
    frames_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Slice { first: bool, key: bool, reference: bool, order: u32 },
    /// Belongs in front of the frame that follows it.
    Prefix,
    /// Belongs to the frame before it.
    Suffix,
}

impl Config {
    /// From the avcC box of a healthy file.
    pub fn parse(avcc: &[u8]) -> Result<Config, String> {
        Self::parse_avcc(avcc).ok_or_else(|| {
            "The reference file's H.264 settings are of a kind that cannot be rebuilt.".to_string()
        })
    }

    fn parse_avcc(avcc: &[u8]) -> Option<Config> {
        if avcc.get(4)? & 3 != 3 {
            return None; // every encoder in practice writes 4-byte lengths
        }
        let mut at = 6;
        let mut sets = Vec::new();
        for list in 0..2 {
            let count = if list == 0 { avcc.get(5)? & 31 } else { at += 1; *avcc.get(at - 1)? };
            let mut units = Vec::new();
            for _ in 0..count {
                let len = u16::from_be_bytes([*avcc.get(at)?, *avcc.get(at + 1)?]) as usize;
                units.push(avcc.get(at + 2..at + 2 + len)?.to_vec());
                at += 2 + len;
            }
            sets.push(units);
        }
        let sps = sets[0].first()?.clone();
        let pps_ids = sets[1]
            .iter()
            .map(|pps| Bits::new(&unescape(pps.get(1..)?)).ue())
            .collect::<Option<Vec<_>>>()?;
        Self::parse_sps(sps, pps_ids)
    }

    fn parse_sps(sps: Vec<u8>, pps_ids: Vec<u32>) -> Option<Config> {
        let raw = unescape(sps.get(1..)?);
        let mut bits = Bits::new(&raw);
        let profile = bits.read(8)?;
        bits.skip(16)?;
        bits.ue()?;
        let mut separate_planes = false;
        if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
            let chroma = bits.ue()?;
            if chroma == 3 {
                separate_planes = bits.flag()?;
            }
            bits.ue()?;
            bits.ue()?;
            bits.skip(1)?;
            if bits.flag()? {
                for list in 0..if chroma == 3 { 12 } else { 8 } {
                    if bits.flag()? {
                        skip_scaling_list(&mut bits, if list < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        let frame_num_bits = bits.ue()? as usize + 4;
        let order_bits = match bits.ue()? {
            0 => Some(bits.ue()? as usize + 4),
            2 => None,
            _ => return None,
        };
        if frame_num_bits > 16 || order_bits.is_some_and(|bits| bits > 16) {
            return None;
        }
        bits.ue()?;
        bits.skip(1)?;
        let width = bits.ue()? + 1;
        let height = bits.ue()? + 1;
        let frames_only = bits.flag()?;
        let macroblocks = width.checked_mul(height)?;
        Some(Config { sps, pps_ids, macroblocks, separate_planes, frame_num_bits, order_bits, frames_only })
    }

    pub fn order_bits(&self) -> Option<usize> {
        self.order_bits
    }

    /// What the unit starting with `head` (its first bytes) is, or None if it
    /// is not something this encoder would have written.
    pub fn unit(&self, head: &[u8], len: usize) -> Option<Unit> {
        let first = *head.first()?;
        if first & 0x80 != 0 {
            return None;
        }
        let reference = first >> 5 & 3 != 0;
        match first & 31 {
            kind @ (1 | 5) => self.slice(head, kind == 5, reference),
            6 if !reference && len > 2 => Some(Unit::Prefix),
            7 if reference && head.get(1..4)? == self.sps.get(1..4)? => Some(Unit::Prefix),
            8 if reference && len < 512 => Some(Unit::Prefix),
            9 if !reference && len == 2 => Some(Unit::Prefix),
            10 | 11 if !reference && len == 1 => Some(Unit::Suffix),
            12 if !reference && head.get(1..)?.iter().take(len - 2).all(|&b| b == 0xff) => {
                Some(Unit::Suffix)
            }
            _ => None,
        }
    }

    fn slice(&self, head: &[u8], key: bool, reference: bool) -> Option<Unit> {
        let raw = unescape(&head[1..]);
        let mut bits = Bits::new(&raw);
        let first_block = bits.ue()?;
        let kind = bits.ue()?;
        let intra = kind % 5 == 2;
        if first_block >= self.macroblocks || kind > 9 || (key && !(intra && reference)) {
            return None;
        }
        if !self.pps_ids.contains(&bits.ue()?) {
            return None;
        }
        if self.separate_planes {
            bits.skip(2)?;
        }
        let frame_num = bits.read(self.frame_num_bits)?;
        if key && frame_num != 0 {
            return None;
        }
        if !self.frames_only && bits.flag()? {
            return None; // interlaced fields
        }
        if key {
            bits.ue()?;
        }
        let order = match self.order_bits {
            Some(n) => bits.read(n)?,
            None => 0,
        };
        Some(Unit::Slice { first: first_block == 0, key, reference, order })
    }
}

fn skip_scaling_list(bits: &mut Bits, size: usize) -> Option<()> {
    let (mut last, mut next) = (8, 8);
    for _ in 0..size {
        if next != 0 {
            next = (last + bits.se()? + 256) % 256;
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// Drop the 0x03 bytes H.264 inserts after two zero bytes.
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}
