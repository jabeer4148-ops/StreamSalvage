//! What the scanner needs to know about a video format, whichever it is.
use super::mp4::Track;
use super::{av1, h264, hevc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    /// Part of a picture. `reference` and `order` are what the display-order
    /// counter needs (H.264 8.2.1, HEVC 8.3.1).
    Slice { first: bool, key: bool, reference: bool, order: u32 },
    /// A picture that is stored with the next one but never shown itself (AV1).
    Hidden,
    /// Belongs in front of the frame that follows it.
    Prefix,
    /// Belongs to the frame before it.
    Suffix,
}

#[derive(Debug, Clone)]
pub enum Video {
    H264(h264::Config),
    Hevc(hevc::Config),
    Av1(av1::Config),
}

/// Bytes from the start of a unit that are enough to recognise it.
pub const HEAD: usize = 68;

impl Video {
    /// From a healthy file's description of its video, and the start of its first frame.
    pub fn parse(track: &Track, first_frame: &[u8]) -> Result<Video, String> {
        let parsed = match &track.codec {
            b"avc1" | b"avc3" => h264::Config::parse(&track.settings).map(Video::H264),
            b"hvc1" | b"hev1" => hevc::Config::parse(&track.settings).map(Video::Hevc),
            b"av01" => av1::Config::parse(first_frame).map(Video::Av1),
            _ => {
                return Err("Only H.264, HEVC and AV1 recordings can be rebuilt. This reference \
                     uses another video format."
                    .into())
            }
        };
        parsed.ok_or_else(|| "The reference file's video settings are of a kind that cannot be rebuilt.".into())
    }

    /// The unit that starts with `head`, and its size in the file.
    pub fn unit(&self, head: &[u8]) -> Option<(Unit, u32)> {
        if let Video::Av1(config) = self {
            return config.unit(head);
        }
        if head.len() < 5 || head[0] != 0 {
            return None; // no unit is 16 MB or longer
        }
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if len == 0 {
            return None;
        }
        let body = &head[4..head.len().min(4 + len)];
        let unit = match self {
            Video::H264(config) => config.unit(body, len),
            Video::Hevc(config) => config.unit(body, len),
            Video::Av1(_) => None,
        };
        unit.map(|unit| (unit, len as u32 + 4))
    }

    /// Whether the scan may pick up again at `head` after damage. Cheap, as it
    /// is asked of every byte of the damaged stretch.
    pub fn may_restart(&self, head: &[u8]) -> bool {
        match self {
            Video::Av1(config) => config.starts_sequence(head),
            _ => head.first() == Some(&0),
        }
    }

    /// Bits of the display-order counter, or None when frames are stored in display order.
    pub fn order_bits(&self) -> Option<usize> {
        match self {
            Video::H264(config) => config.order_bits(),
            Video::Hevc(config) => Some(config.order_bits()),
            Video::Av1(_) => None,
        }
    }
}

/// Drop the 0x03 bytes H.264 and HEVC insert after two zero bytes.
pub fn unescape(data: &[u8]) -> Vec<u8> {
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
