//! Rebuilds the index of an MP4 whose recording was cut short.
//!
//! A crash leaves the video and sound on disk but not the index (`moov`) that
//! says where each frame starts, and FFmpeg cannot open a file without one. A
//! short healthy recording made with the same settings supplies the track
//! descriptions; this module then walks the damaged file from the start,
//! recognises each H.264 frame and AAC frame, and writes a new index.
mod aac;
mod aac_tables;
mod bits;
mod h264;
mod mp4;
#[cfg(test)]
mod tests;

use h264::Unit;
use mp4::{Movie, Sample, Track};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub video_frames: usize,
    pub audio_frames: usize,
    pub seconds: f64,
    /// Bytes that could not be recognised and were left out.
    pub skipped_bytes: u64,
}

const NO_MATCH: &str = "The recording does not match the reference file. Record a new reference \
     clip with exactly the same recording settings (encoder, resolution, frame rate and audio) and \
     try again.";

/// Rebuild `broken` into `output` using the settings of `reference`.
pub fn rebuild_index(broken: &Path, reference: &Path, output: &Path) -> Result<Report, String> {
    let movie = Movie::read(reference)?;
    let format = Format::new(&movie, reference)?;
    let (start, end) = media_range(broken)?;
    let mut scan = Scan::new(broken, &format, end).map_err(|e| format!("Could not read the recording: {e}"))?;
    scan.run(start).map_err(|e| format!("Could not read the recording: {e}"))?;

    let recovered = (end - start).saturating_sub(scan.skipped);
    if scan.frames.is_empty() || recovered < (end - start) / 2 {
        return Err(NO_MATCH.into());
    }
    let report = Report {
        video_frames: scan.frames.len(),
        audio_frames: scan.sound.iter().map(Vec::len).sum(),
        seconds: scan.frames.iter().map(|f| f.duration as f64).sum::<f64>()
            / format.video.timescale as f64,
        skipped_bytes: scan.skipped,
    };
    let written = write(broken, output, &movie, &format, scan);
    if let Err(e) = written {
        let _ = std::fs::remove_file(output);
        return Err(format!("Could not write the repaired file: {e}"));
    }
    Ok(report)
}

/// Decode the start of a rebuilt file. A reference with the wrong settings can
/// still produce an index, but the picture then fails to decode.
pub fn check_decodes(ffmpeg: &Path, file: &Path) -> Result<(), String> {
    let result = Command::new(ffmpeg)
        .args(["-v", "error", "-t", "5", "-i"])
        .arg(file)
        .args(["-map", "0:v:0", "-f", "null", "-"])
        .output()
        .map_err(|e| format!("Failed to run FFmpeg: {e}"))?;
    let problems = String::from_utf8_lossy(&result.stderr).lines().count();
    if result.status.success() && problems <= 3 {
        Ok(())
    } else {
        Err(NO_MATCH.into())
    }
}

/// True when the recording was cut short before its index was written.
pub fn index_is_missing(file: &Path) -> bool {
    mp4::top_level(file).is_ok_and(|boxes| {
        boxes.iter().any(|b| &b.0 == b"mdat") && !boxes.iter().any(|b| matches!(&b.0, b"moov" | b"moof"))
    })
}

/// Where the recorded media starts and ends in the damaged file.
fn media_range(broken: &Path) -> Result<(u64, u64), String> {
    let boxes = mp4::top_level(broken).map_err(|e| format!("Could not open the recording: {e}"))?;
    boxes
        .iter()
        .filter(|b| &b.0 == b"mdat")
        .map(|b| (b.1, b.2))
        .max_by_key(|(start, end)| end - start)
        .filter(|(start, end)| end > start)
        .ok_or_else(|| "This file contains no recorded video data, so there is nothing to rebuild.".into())
}

struct Format<'a> {
    video: &'a Track,
    h264: h264::Config,
    /// Sound tracks in the order the recorder writes them.
    audio: Vec<(&'a Track, aac::Config)>,
}

impl<'a> Format<'a> {
    fn new(movie: &'a Movie, reference: &Path) -> Result<Self, String> {
        let video = movie
            .tracks
            .iter()
            .find(|t| &t.kind == b"vide")
            .ok_or("The reference file has no video in it.")?;
        if !matches!(&video.codec, b"avc1" | b"avc3") {
            return Err("Only H.264 recordings can be rebuilt so far. This reference uses another \
                 video format, such as HEVC or AV1."
                .into());
        }
        if video.sizes.is_empty() || video.ticks == 0 {
            return Err("The reference file has no finished video in it. Record a few seconds and \
                 stop the recording normally."
                .into());
        }
        let h264 = h264::Config::parse(&video.settings)?;
        let mut audio = Vec::new();
        for track in movie.tracks.iter().filter(|t| &t.kind == b"soun") {
            if &track.codec != b"mp4a" {
                return Err("Only AAC sound can be rebuilt so far. This reference uses another \
                     audio format."
                    .into());
            }
            audio.push((track, aac::Config::parse(&track.settings)?));
        }
        audio.sort_by_key(|(track, _)| track.first_offset);
        let format = Format { video, h264, audio };
        format.check_against(reference)?;
        Ok(format)
    }

    /// The healthy file's index says how long each sound frame is. If measuring
    /// them gives other answers, this encoder does something unsupported, and
    /// it is better to say so than to produce noise.
    fn check_against(&self, reference: &Path) -> Result<(), String> {
        let mut source = Source::open(reference).map_err(|e| e.to_string())?;
        for (track, config) in &self.audio {
            for (&size, &offset) in track.sizes.iter().zip(&track.offsets).take(300) {
                let data = source.at(offset, aac::MAX_FRAME).map_err(|e| e.to_string())?;
                if config.frame_len(data) != Some(size as usize) {
                    return Err("The sound in this recording is stored in a way that cannot be rebuilt yet.".into());
                }
            }
        }
        Ok(())
    }
}

/// Buffered random access to a file that may be tens of gigabytes long.
struct Source {
    file: File,
    len: u64,
    start: u64,
    buffer: Vec<u8>,
}

impl Source {
    const BLOCK: usize = 1 << 20;

    fn open(path: &Path) -> std::io::Result<Source> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Source { file, len, start: 0, buffer: Vec::new() })
    }

    /// Up to `want` bytes from `at`; fewer only at the end of the file.
    fn at(&mut self, at: u64, want: usize) -> std::io::Result<&[u8]> {
        let want = want.min(self.len.saturating_sub(at) as usize);
        let held = self.start..self.start + self.buffer.len() as u64;
        if want > 0 && !(held.contains(&at) && at + want as u64 <= held.end) {
            let size = (self.len - at).min(Self::BLOCK.max(want) as u64) as usize;
            self.buffer.resize(size, 0);
            self.file.seek(SeekFrom::Start(at))?;
            self.file.read_exact(&mut self.buffer)?;
            self.start = at;
        }
        let from = if want == 0 { 0 } else { (at - self.start) as usize };
        Ok(&self.buffer[from..from + want])
    }
}

/// What was found at one position.
enum Found {
    Video(Unit, u32),
    /// A video unit that runs past the end of the file: the recording stopped here.
    CutOff,
    Sound(u32),
    Nothing,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    at: u64,
    size: u32,
    duration: u32,
    key: bool,
    reference: bool,
    order: u32,
    has_picture: bool,
}

struct Scan<'a> {
    format: &'a Format<'a>,
    here: Source,
    ahead: Source,
    end: u64,
    frames: Vec<Frame>,
    sound: Vec<Vec<Frame>>,
    open: Option<Frame>,
    skipped: u64,
    /// Set after damage: pictures cannot be decoded until the next key frame.
    awaiting_key: bool,
}

impl<'a> Scan<'a> {
    fn new(broken: &Path, format: &'a Format<'a>, end: u64) -> std::io::Result<Self> {
        Ok(Scan {
            format,
            here: Source::open(broken)?,
            ahead: Source::open(broken)?,
            end,
            frames: Vec::new(),
            sound: vec![Vec::new(); format.audio.len()],
            open: None,
            skipped: 0,
            awaiting_key: true,
        })
    }

    fn run(&mut self, start: u64) -> std::io::Result<()> {
        let mut at = start;
        while at < self.end {
            match self.find(at)? {
                Found::Video(unit, size) => {
                    self.add_unit(at, unit, size);
                    at += size as u64;
                }
                Found::Sound(size) => {
                    self.close_frame();
                    let track = self.next_sound_track();
                    let duration = self.format.audio[track].0.ticks;
                    self.sound[track].push(Frame {
                        at, size, duration, key: true, reference: false, order: 0, has_picture: false,
                    });
                    at += size as u64;
                }
                Found::CutOff => {
                    // Whatever part of this picture was written is unusable.
                    self.open = None;
                    break;
                }
                Found::Nothing => {
                    self.close_frame();
                    let resumed = self.resume_after(at)?;
                    if let Some(next) = resumed {
                        self.skipped += next - at;
                        self.awaiting_key = true;
                        at = next;
                    } else {
                        // Nothing but a partly written frame, or damage, is left.
                        if self.end - at > aac::MAX_FRAME as u64 {
                            self.skipped += self.end - at;
                        }
                        break;
                    }
                }
            }
        }
        self.close_frame();
        Ok(())
    }

    /// Identify what starts at `at`, confirmed by something valid following it.
    fn find(&mut self, at: u64) -> std::io::Result<Found> {
        if let Some((unit, size)) = Self::unit_at(&mut self.here, self.format, self.end, at)? {
            let next = at + size as u64;
            if next > self.end {
                // Only a real picture can be cut off; anything else is a chance match.
                if matches!(unit, Unit::Slice { .. }) && size < 16 << 20 {
                    return Ok(Found::CutOff);
                }
            } else if next == self.end
                || Self::unit_at(&mut self.ahead, self.format, self.end, next)?.is_some()
                || Self::sound_at(&mut self.ahead, self.format, self.end, next)?.is_some()
                || self.end - next < aac::MAX_FRAME as u64
            {
                return Ok(Found::Video(unit, size));
            }
        }
        Ok(match Self::sound_at(&mut self.here, self.format, self.end, at)? {
            Some(size) => Found::Sound(size),
            None => Found::Nothing,
        })
    }

    fn unit_at(source: &mut Source, format: &Format, end: u64, at: u64) -> std::io::Result<Option<(Unit, u32)>> {
        let room = end.saturating_sub(at).min(68) as usize;
        let head = source.at(at, room)?;
        if head.len() < 5 || head[0] != 0 {
            return Ok(None); // no unit is 16 MB or longer
        }
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if len == 0 {
            return Ok(None);
        }
        let body = &head[4..head.len().min(4 + len)];
        Ok(format.h264.unit(body, len).map(|unit| (unit, len as u32 + 4)))
    }

    fn sound_at(source: &mut Source, format: &Format, end: u64, at: u64) -> std::io::Result<Option<u32>> {
        let room = end.saturating_sub(at).min(aac::MAX_FRAME as u64) as usize;
        let data = source.at(at, room)?;
        let mut tried: Vec<&aac::Config> = Vec::new();
        for (_, config) in &format.audio {
            if !tried.contains(&config) {
                if let Some(len) = config.frame_len(data) {
                    return Ok(Some(len as u32));
                }
                tried.push(config);
            }
        }
        Ok(None)
    }

    fn add_unit(&mut self, at: u64, unit: Unit, size: u32) {
        let begins = match unit {
            Unit::Slice { first, .. } => first,
            Unit::Prefix => true,
            Unit::Suffix => false,
        };
        if begins && self.open.is_some_and(|f| f.has_picture) {
            self.close_frame();
        }
        let duration = self.format.video.ticks;
        let frame = self.open.get_or_insert(Frame {
            at, size: 0, duration, key: false, reference: false, order: 0, has_picture: false,
        });
        frame.size += size;
        if let Unit::Slice { key, reference, order, .. } = unit {
            frame.key = key;
            frame.reference = reference;
            frame.order = order;
            frame.has_picture = true;
        }
    }

    fn close_frame(&mut self) {
        if let Some(frame) = self.open.take().filter(|f| f.has_picture) {
            if self.awaiting_key && !frame.key {
                self.skipped += frame.size as u64;
                return;
            }
            if self.awaiting_key {
                self.awaiting_key = false;
                if !self.frames.is_empty() {
                    self.realign();
                }
            }
            self.frames.push(frame);
        }
    }

    /// Recorders write sound in time order, so the next frame belongs to
    /// whichever track is furthest behind.
    fn next_sound_track(&self) -> usize {
        (0..self.sound.len())
            .min_by(|&a, &b| self.sound_seconds(a).total_cmp(&self.sound_seconds(b)))
            .unwrap_or(0)
    }

    fn sound_seconds(&self, track: usize) -> f64 {
        let ticks: u64 = self.sound[track].iter().map(|f| f.duration as u64).sum();
        ticks as f64 / self.format.audio[track].0.timescale as f64
    }

    /// First position after damage where a full picture starts again.
    fn resume_after(&mut self, from: u64) -> std::io::Result<Option<u64>> {
        for at in from + 1..self.end {
            if self.here.at(at, 1)?.first() != Some(&0) {
                continue;
            }
            let key = |unit: &Unit| matches!(unit, Unit::Slice { first: true, .. } | Unit::Prefix);
            let found = Self::unit_at(&mut self.here, self.format, self.end, at)?;
            if found.as_ref().is_some_and(|(unit, _)| key(unit)) {
                if let Found::Video(_, size) = self.find(at)? {
                    // One match can be chance; a run of them is not.
                    let mut next = at + size as u64;
                    let mut run = 1;
                    while run < 4 && next < self.end {
                        match self.find(next)? {
                            Found::Video(_, size) | Found::Sound(size) => next += size as u64,
                            _ => break,
                        }
                        run += 1;
                    }
                    if run == 4 {
                        return Ok(Some(at));
                    }
                }
            }
        }
        Ok(None)
    }

    /// After a gap, stretch the last frame of whichever track lost more, so
    /// picture and sound stay together.
    fn realign(&mut self) {
        let video_scale = self.format.video.timescale as f64;
        let video: f64 = self.frames.iter().map(|f| f.duration as f64).sum::<f64>() / video_scale;
        let ends: Vec<f64> = (0..self.sound.len()).map(|t| self.sound_seconds(t)).collect();
        let latest = ends.iter().copied().fold(video, f64::max);
        if let Some(frame) = self.frames.last_mut() {
            frame.duration += ((latest - video) * video_scale) as u32;
        }
        for (track, end) in ends.into_iter().enumerate() {
            let scale = self.format.audio[track].0.timescale as f64;
            if let Some(frame) = self.sound[track].last_mut() {
                frame.duration += ((latest - end) * scale) as u32;
            }
        }
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// How many frames later than it is decoded each frame is shown.
fn display_delays(frames: &[Frame], order_bits: Option<usize>, usual: u32) -> Vec<u32> {
    let Some(bits) = order_bits else { return vec![0; frames.len()] };
    let wrap = 1i64 << bits;
    let mut shown = vec![0i64; frames.len()];
    let mut start = 0;
    while start < frames.len() {
        let end = (start + 1..frames.len()).find(|&i| frames[i].key).unwrap_or(frames.len());
        // Undo the wrap-around of the display counter (H.264, 8.2.1.1).
        let (mut base, mut last) = (0i64, 0i64);
        let mut order: Vec<(i64, usize)> = Vec::with_capacity(end - start);
        for (i, frame) in frames.iter().enumerate().take(end).skip(start) {
            let low = frame.order as i64;
            let high = if low < last && last - low >= wrap / 2 {
                base + wrap
            } else if low > last && low - last > wrap / 2 {
                base - wrap
            } else {
                base
            };
            if frame.reference {
                (base, last) = (high, low);
            }
            order.push((high + low, i));
        }
        order.sort_unstable();
        // Where the recording stops, frames shown earlier than ones already
        // written may be missing. The counter still says where the rest belong.
        let first = order[0].0;
        let step = order.iter().fold(0, |step, (o, _)| gcd(step, o - first)).max(1);
        let cut_off = end == frames.len()
            && order.last().is_some_and(|(last, _)| (last - first) / step < order.len() as i64 + 32);
        for (rank, (order, i)) in order.into_iter().enumerate() {
            let place = if cut_off { (order - first) / step } else { rank as i64 };
            shown[i] = start as i64 + place;
        }
        start = end;
    }
    let behind = |i: usize| i as i64 - shown[i];
    let needed = (0..frames.len()).map(behind).max().unwrap_or(0).max(usual as i64);
    (0..frames.len()).map(|i| (needed - behind(i)) as u32).collect()
}

/// Copy the recognised frames into `output` and append the new index.
fn write(broken: &Path, output: &Path, movie: &Movie, format: &Format, scan: Scan) -> std::io::Result<()> {
    let usual = format.video.start / format.video.ticks;
    let delays = display_delays(&scan.frames, format.h264.order_bits(), usual);

    let mut pieces: Vec<(usize, usize, Frame)> = Vec::new();
    pieces.extend(scan.frames.iter().enumerate().map(|(i, f)| (0, i, *f)));
    for (track, frames) in scan.sound.iter().enumerate() {
        pieces.extend(frames.iter().enumerate().map(|(i, f)| (track + 1, i, *f)));
    }
    pieces.sort_unstable_by_key(|(_, _, frame)| frame.at);

    let mut out = BufWriter::with_capacity(1 << 20, File::create(output)?);
    out.write_all(b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41")?;
    let header_at = 32u64;
    out.write_all(b"\0\0\0\x01mdat\0\0\0\0\0\0\0\0")?;
    let mut position = header_at + 16;

    let mut input = File::open(broken)?;
    let mut tracks = vec![Vec::new(); scan.sound.len() + 1];
    let mut from = 0;
    let mut pending = 0u64;
    for (track, i, frame) in &pieces {
        if frame.at != from + pending {
            copy(&mut input, &mut out, from, pending)?;
            (from, pending) = (frame.at, 0);
        }
        pending += frame.size as u64;
        tracks[*track].push(Sample {
            offset: position,
            size: frame.size,
            duration: frame.duration,
            delay: if *track == 0 { delays[*i] } else { 0 },
            key: frame.key,
        });
        position += frame.size as u64;
    }
    copy(&mut input, &mut out, from, pending)?;

    let descriptions = std::iter::once(format.video).chain(format.audio.iter().map(|(track, _)| *track));
    let tracks: Vec<_> = descriptions.zip(tracks).filter(|(_, samples)| !samples.is_empty()).collect();
    out.write_all(&mp4::index(movie, &tracks))?;
    out.seek(SeekFrom::Start(header_at + 8))?;
    out.write_all(&(position - header_at).to_be_bytes())?;
    out.flush()
}

fn copy(input: &mut File, out: &mut impl Write, from: u64, len: u64) -> std::io::Result<()> {
    if len == 0 {
        return Ok(());
    }
    input.seek(SeekFrom::Start(from))?;
    std::io::copy(&mut input.take(len), out).map(|_| ())
}
