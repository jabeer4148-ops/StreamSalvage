//! Measures raw AAC-LC frames.
//!
//! An MP4 stores AAC frames back to back with nothing marking where one ends;
//! the sizes live only in the index a crash destroys. The one reliable way to
//! find the end of a frame is to read its syntax through to the end marker
//! (ISO/IEC 14496-3, 4.4.2), so this walks every element without decoding sound.
use super::aac_tables as tables;
use super::bits::Bits;
use std::sync::OnceLock;

const LONG_48: [u16; 50] = [
    0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 88, 96, 108, 120, 132, 144, 160,
    176, 196, 216, 240, 264, 292, 320, 352, 384, 416, 448, 480, 512, 544, 576, 608, 640, 672, 704,
    736, 768, 800, 832, 864, 896, 928, 1024,
];
const LONG_32: [u16; 52] = [
    0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 88, 96, 108, 120, 132, 144, 160,
    176, 196, 216, 240, 264, 292, 320, 352, 384, 416, 448, 480, 512, 544, 576, 608, 640, 672, 704,
    736, 768, 800, 832, 864, 896, 928, 960, 992, 1024,
];
const SHORT: [u16; 15] = [0, 4, 8, 12, 16, 20, 28, 36, 44, 56, 68, 80, 96, 112, 128];

const SINGLE: u32 = 0;
const PAIR: u32 = 1;
const LOW_FREQUENCY: u32 = 3;
const DATA: u32 = 4;
const FILL: u32 = 6;
const END: u32 = 7;

/// Largest frame the format allows: 6144 bits per channel, up to 8 channels.
pub const MAX_FRAME: usize = 6144;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    long_bands: &'static [u16],
    /// The channel elements every frame must contain, in order.
    layout: &'static [u32],
}

impl Config {
    /// From the AudioSpecificConfig stored in a healthy file's sample description.
    pub fn parse(asc: &[u8]) -> Result<Config, String> {
        let mut bits = Bits::new(asc);
        let mut read = |n| bits.read(n).ok_or("The reference file's audio settings are damaged.");
        let object_type = read(5)?;
        let rate = read(4)?;
        let channels = read(4)?;
        if object_type != 2 {
            return Err("Only standard AAC (AAC-LC) sound can be rebuilt.".into());
        }
        let long_bands: &[u16] = match rate {
            3 | 4 => &LONG_48,
            5 => &LONG_32,
            _ => return Err("Only 48, 44.1 and 32 kHz sound can be rebuilt.".into()),
        };
        let layout: &[u32] = match channels {
            1 => &[SINGLE],
            2 => &[PAIR],
            3 => &[SINGLE, PAIR],
            4 => &[SINGLE, PAIR, SINGLE],
            5 => &[SINGLE, PAIR, PAIR],
            6 => &[SINGLE, PAIR, PAIR, LOW_FREQUENCY],
            7 => &[SINGLE, PAIR, PAIR, PAIR, LOW_FREQUENCY],
            _ => return Err("This audio channel layout cannot be rebuilt.".into()),
        };
        Ok(Config { long_bands, layout })
    }

    /// Length in bytes of the AAC frame at the start of `data`, or None if
    /// there is no complete, valid frame there.
    pub fn frame_len(&self, data: &[u8]) -> Option<usize> {
        let mut bits = Bits::new(data);
        let mut seen = 0;
        loop {
            match bits.read(3)? {
                END => break,
                FILL => {
                    let mut count = bits.read(4)? as usize;
                    if count == 15 {
                        count = count + bits.read(8)? as usize - 1;
                    }
                    bits.skip(count * 8)?;
                }
                DATA => {
                    bits.skip(4)?;
                    let aligned = bits.flag()?;
                    let mut count = bits.read(8)? as usize;
                    if count == 255 {
                        count += bits.read(8)? as usize;
                    }
                    if aligned {
                        bits.align();
                    }
                    bits.skip(count * 8)?;
                }
                element => {
                    if self.layout.get(seen) != Some(&element) {
                        return None;
                    }
                    seen += 1;
                    bits.skip(4)?;
                    if element == PAIR {
                        self.pair(&mut bits)?;
                    } else {
                        self.channel(&mut bits, None)?;
                    }
                }
            }
        }
        (seen == self.layout.len()).then(|| bits.bytes_read())
    }

    fn pair(&self, bits: &mut Bits) -> Option<()> {
        let mut shared = None;
        if bits.flag()? {
            let info = self.window(bits)?;
            match bits.read(2)? {
                1 => (0..info.groups.len()).try_for_each(|_| bits.skip(info.max_band))?,
                3 => return None,
                _ => {}
            }
            shared = Some(info);
        }
        self.channel(bits, shared.as_ref())?;
        self.channel(bits, shared.as_ref())
    }

    fn window(&self, bits: &mut Bits) -> Option<Window> {
        if bits.flag()? {
            return None; // reserved bit
        }
        let short = bits.read(2)? == 2;
        bits.skip(1)?;
        let bands: &'static [u16] = if short { &SHORT } else { self.long_bands };
        let max_band = bits.read(if short { 4 } else { 6 })? as usize;
        let mut groups = vec![1];
        if short {
            for _ in 0..7 {
                if bits.flag()? {
                    *groups.last_mut()? += 1;
                } else {
                    groups.push(1);
                }
            }
        } else if bits.flag()? {
            return None; // prediction does not exist in AAC-LC
        }
        (max_band < bands.len()).then_some(Window { short, bands, max_band, groups })
    }

    fn channel(&self, bits: &mut Bits, shared: Option<&Window>) -> Option<()> {
        let gain = bits.read(8)? as i32;
        let own;
        let window = match shared {
            Some(window) => window,
            None => {
                own = self.window(bits)?;
                &own
            }
        };
        let sections = sections(bits, window)?;
        scale_factors(bits, &sections, gain)?;
        if bits.flag()? {
            if window.short {
                return None;
            }
            let pulses = bits.read(2)? as usize + 1;
            bits.skip(6 + pulses * 9)?;
        }
        if bits.flag()? {
            noise_shaping(bits, window)?;
        }
        if bits.flag()? {
            return None; // gain control does not exist in AAC-LC
        }
        for section in &sections {
            spectrum(bits, section)?;
        }
        Some(())
    }
}

struct Window {
    short: bool,
    bands: &'static [u16],
    max_band: usize,
    /// Number of windows in each group (a single 1 for long windows).
    groups: Vec<usize>,
}

/// A run of bands coded with the same codebook.
struct Section {
    book: u32,
    bands: usize,
    coefficients: usize,
}

fn sections(bits: &mut Bits, window: &Window) -> Option<Vec<Section>> {
    let (width, escape) = if window.short { (3, 7) } else { (5, 31) };
    let mut out = Vec::new();
    for windows in &window.groups {
        let mut band = 0;
        while band < window.max_band {
            let book = bits.read(4)?;
            let mut end = band;
            loop {
                let step = bits.read(width)?;
                end += step as usize;
                if step != escape {
                    break;
                }
            }
            if book == 12 || end > window.max_band {
                return None;
            }
            let span = (window.bands[end] - window.bands[band]) as usize;
            out.push(Section { book, bands: end - band, coefficients: span * windows });
            band = end;
        }
    }
    Some(out)
}

fn scale_factors(bits: &mut Bits, sections: &[Section], gain: i32) -> Option<()> {
    let table = &books().scale;
    let mut level = gain;
    let mut noise_started = false;
    for section in sections {
        for _ in 0..section.bands {
            match section.book {
                0 => {}
                13 if !noise_started => {
                    noise_started = true;
                    bits.skip(9)?;
                }
                13..=15 => {
                    table.next(bits)?;
                }
                _ => {
                    level += table.next(bits)? as i32 - 60;
                    if !(0..=255).contains(&level) {
                        return None;
                    }
                }
            }
        }
    }
    Some(())
}

fn noise_shaping(bits: &mut Bits, window: &Window) -> Option<()> {
    let (windows, filters, length, order, max_order) =
        if window.short { (8, 1, 4, 3, 7) } else { (1, 2, 6, 5, 12) };
    for _ in 0..windows {
        let count = bits.read(filters)?;
        if count == 0 {
            continue;
        }
        let resolution = bits.read(1)? as usize + 3;
        for _ in 0..count {
            bits.skip(length)?;
            let order = bits.read(order)? as usize;
            if order > max_order {
                return None;
            }
            if order > 0 {
                bits.skip(1)?;
                let compressed = bits.read(1)? as usize;
                bits.skip(order * (resolution - compressed))?;
            }
        }
    }
    Some(())
}

fn spectrum(bits: &mut Bits, section: &Section) -> Option<()> {
    if section.book == 0 || section.book > 11 {
        return Some(());
    }
    let table = &books().spectrum[section.book as usize - 1];
    for _ in 0..section.coefficients / table.values {
        let index = table.next(bits)?;
        bits.skip(table.signs[index] as usize)?;
        if section.book == 11 {
            for value in [index / 17, index % 17] {
                if value == 16 {
                    let mut extra = 4;
                    while bits.flag()? {
                        extra += 1;
                        if extra > 12 {
                            return None;
                        }
                    }
                    bits.skip(extra)?;
                }
            }
        }
    }
    Some(())
}

/// Huffman decoder: one lookup on the next `width` bits gives index and length.
struct Book {
    width: usize,
    lookup: Vec<(u16, u8)>,
    /// Coefficients per codeword, and sign bits that follow each codeword.
    values: usize,
    signs: Vec<u8>,
}

impl Book {
    fn new(codes: impl Iterator<Item = (u32, u8)> + Clone) -> Book {
        let width = codes.clone().map(|(_, len)| len).max().unwrap_or(0) as usize;
        let mut lookup = vec![(0, 0); 1 << width];
        for (index, (code, len)) in codes.enumerate() {
            let free = width - len as usize;
            let first = (code as usize) << free;
            lookup[first..first + (1 << free)].fill((index as u16, len));
        }
        Book { width, lookup, values: 0, signs: Vec::new() }
    }

    /// `base` is the number of values each coefficient can take. Codebooks
    /// whose values are magnitudes carry one sign bit per non-zero value.
    fn spectrum(codes: &[(u16, u8)], values: usize, base: usize, magnitudes: bool) -> Book {
        let mut book = Book::new(codes.iter().map(|&(code, len)| (code as u32, len)));
        book.values = values;
        book.signs = (0..codes.len())
            .map(|index| {
                let digits = (0..values as u32).map(|d| index / base.pow(d) % base);
                if magnitudes { digits.filter(|&v| v != 0).count() as u8 } else { 0 }
            })
            .collect();
        book
    }

    fn next(&self, bits: &mut Bits) -> Option<usize> {
        let (index, len) = self.lookup[bits.peek(self.width) as usize];
        bits.skip(len as usize)?;
        Some(index as usize)
    }
}

struct Books {
    spectrum: [Book; 11],
    scale: Book,
}

fn books() -> &'static Books {
    static BOOKS: OnceLock<Books> = OnceLock::new();
    BOOKS.get_or_init(|| Books {
        spectrum: [
            Book::spectrum(&tables::SPECTRUM_1, 4, 3, false),
            Book::spectrum(&tables::SPECTRUM_2, 4, 3, false),
            Book::spectrum(&tables::SPECTRUM_3, 4, 3, true),
            Book::spectrum(&tables::SPECTRUM_4, 4, 3, true),
            Book::spectrum(&tables::SPECTRUM_5, 2, 9, false),
            Book::spectrum(&tables::SPECTRUM_6, 2, 9, false),
            Book::spectrum(&tables::SPECTRUM_7, 2, 8, true),
            Book::spectrum(&tables::SPECTRUM_8, 2, 8, true),
            Book::spectrum(&tables::SPECTRUM_9, 2, 13, true),
            Book::spectrum(&tables::SPECTRUM_10, 2, 13, true),
            Book::spectrum(&tables::SPECTRUM_11, 2, 17, true),
        ],
        scale: Book::new(tables::SCALEFACTOR.iter().copied()),
    })
}
