//! GoPro cameras put a label in front of everything they store: `GP`, what it
//! is, how long it is, and its timing. That says exactly where each frame is,
//! also in between the camera data that would otherwise be hard to step over.
use super::mp4::be32;

/// Length of a label.
pub const LABEL: u64 = 16;
/// A label for anything larger is damaged, or not a label.
const MAX_ITEM: u32 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Video,
    Sound,
    /// Time code, or what the camera's sensors measured.
    Other,
}

/// What the label at the start of `data` announces, and its length without the label.
pub fn label(data: &[u8]) -> Option<(Kind, u32)> {
    if !data.starts_with(b"GP") {
        return None;
    }
    let kind = match *data.get(2)? {
        0 => Kind::Video,
        4 => Kind::Sound,
        1..=15 => Kind::Other,
        _ => return None,
    };
    let size = be32(data, 4)?;
    (data.len() >= LABEL as usize && (1..=MAX_ITEM).contains(&size)).then_some((kind, size))
}
