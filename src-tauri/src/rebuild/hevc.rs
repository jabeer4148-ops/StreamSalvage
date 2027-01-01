//! Recognises HEVC (H.265) frames from their headers, using the settings
//! (SPS/PPS) of a healthy file made by the same encoder.
use super::bits::Bits;
use super::video::{unescape, Unit};

#[derive(Debug, Clone)]
pub struct Config {
    pictures: Vec<PictureSet>,
    separate_planes: bool,
    order_bits: usize,
    /// Coding blocks in a picture, and the bits needed to number them.
    blocks: u32,
    block_bits: usize,
}

#[derive(Debug, Clone)]
struct PictureSet {
    id: u32,
    dependent_slices: bool,
    output_flag: bool,
    extra_bits: usize,
}

impl Config {
    /// From the hvcC box of a healthy file.
    pub fn parse(hvcc: &[u8]) -> Option<Config> {
        if hvcc.get(21)? & 3 != 3 {
            return None; // every encoder in practice writes 4-byte lengths
        }
        let mut at = 23;
        let mut sps = None;
        let mut pictures = Vec::new();
        for _ in 0..*hvcc.get(22)? {
            let kind = hvcc.get(at)? & 63;
            let count = u16::from_be_bytes([*hvcc.get(at + 1)?, *hvcc.get(at + 2)?]);
            at += 3;
            for _ in 0..count {
                let len = u16::from_be_bytes([*hvcc.get(at)?, *hvcc.get(at + 1)?]) as usize;
                let unit = hvcc.get(at + 2..at + 2 + len)?;
                at += 2 + len;
                match kind {
                    33 if sps.is_none() => sps = Some(unescape(unit.get(2..)?)),
                    34 => pictures.push(PictureSet::parse(&unescape(unit.get(2..)?))?),
                    _ => {}
                }
            }
        }
        Self::parse_sps(&sps?, pictures).filter(|config| !config.pictures.is_empty())
    }

    fn parse_sps(sps: &[u8], pictures: Vec<PictureSet>) -> Option<Config> {
        let mut bits = Bits::new(sps);
        bits.skip(4)?;
        let layers = bits.read(3)? as usize;
        bits.skip(1)?;
        // Profile, tier and level: 96 bits for the stream, then per sub-layer.
        bits.skip(96)?;
        let mut present = Vec::new();
        for _ in 0..layers {
            present.push((bits.flag()?, bits.flag()?));
        }
        if layers > 0 {
            bits.skip(2 * (8 - layers))?;
        }
        for (profile, level) in present {
            bits.skip(if profile { 88 } else { 0 } + if level { 8 } else { 0 })?;
        }
        bits.ue()?;
        let separate_planes = bits.ue()? == 3 && bits.flag()?;
        let (width, height) = (bits.ue()?, bits.ue()?);
        if bits.flag()? {
            for _ in 0..4 {
                bits.ue()?;
            }
        }
        bits.ue()?;
        bits.ue()?;
        let order_bits = bits.ue()? as usize + 4;
        for _ in if bits.flag()? { 0 } else { layers }..=layers {
            for _ in 0..3 {
                bits.ue()?;
            }
        }
        let block_size = bits.ue()? + 3 + bits.ue()?;
        if order_bits > 16 || !(4..=6).contains(&block_size) || width == 0 || height == 0 {
            return None;
        }
        let blocks = width.div_ceil(1 << block_size) * height.div_ceil(1 << block_size);
        let block_bits = (32 - (blocks - 1).leading_zeros()) as usize;
        Some(Config { pictures, separate_planes, order_bits, blocks, block_bits })
    }

    pub fn order_bits(&self) -> usize {
        self.order_bits
    }

    /// What the unit starting with `head` (its first bytes) is, or None if it
    /// is not something this encoder would have written.
    pub fn unit(&self, head: &[u8], len: usize) -> Option<Unit> {
        let (&first, &second) = (head.first()?, head.get(1)?);
        // Forbidden bit, layer number, and a temporal layer that is never zero.
        if first & 0x81 != 0 || second >> 3 != 0 || second & 7 == 0 {
            return None;
        }
        let base_layer = second & 7 == 1;
        match first >> 1 {
            kind @ (0..=9 | 16..=21) if len > 3 => self.slice(&head[2..], kind, base_layer),
            32..=34 if base_layer && len < 1024 => Some(Unit::Prefix),
            35 if len == 3 => Some(Unit::Prefix),
            36 | 37 if len == 2 => Some(Unit::Suffix),
            38 if head[2..].iter().take(len - 3).all(|&b| b == 0xff) => Some(Unit::Suffix),
            39 if len > 3 => Some(Unit::Prefix),
            40 if len > 3 => Some(Unit::Suffix),
            _ => None,
        }
    }

    fn slice(&self, body: &[u8], kind: u8, base_layer: bool) -> Option<Unit> {
        let raw = unescape(body);
        let mut bits = Bits::new(&raw);
        let key = kind >= 16;
        if key && !base_layer {
            return None;
        }
        let first = bits.flag()?;
        if key {
            bits.skip(1)?;
        }
        let id = bits.ue()?;
        let set = self.pictures.iter().find(|set| set.id == id)?;
        if !first {
            let dependent = set.dependent_slices && bits.flag()?;
            if !(1..self.blocks).contains(&bits.read(self.block_bits)?) {
                return None;
            }
            if dependent {
                return Some(Unit::Suffix); // takes the rest from the slice before it
            }
        }
        bits.skip(set.extra_bits)?;
        let slice_type = bits.ue()?;
        if slice_type > 2 || (key && slice_type != 2) {
            return None;
        }
        bits.skip(set.output_flag as usize + if self.separate_planes { 2 } else { 0 })?;
        let order = if matches!(kind, 19 | 20) { 0 } else { bits.read(self.order_bits)? };
        // Pictures that later ones may not count from: 8.3.1.
        let counted = base_layer && (key || (kind < 6 && kind % 2 == 1));
        Some(Unit::Slice { first, key, reference: counted, order })
    }
}

impl PictureSet {
    fn parse(pps: &[u8]) -> Option<PictureSet> {
        let mut bits = Bits::new(pps);
        let id = bits.ue()?;
        bits.ue()?;
        Some(PictureSet {
            id,
            dependent_slices: bits.flag()?,
            output_flag: bits.flag()?,
            extra_bits: bits.read(3)? as usize,
        })
    }
}
