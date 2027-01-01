//! Rebuilds the index of an MP4 whose recording was cut short.
//!
//! A crash leaves the video and sound on disk but not the index (`moov`) that
//! says where each frame starts, and FFmpeg cannot open a file without one. A
//! short healthy recording made with the same settings supplies the track
//! descriptions; this module then walks the damaged file from the start,
//! recognises each video and sound frame, and writes a new index.
mod aac;
mod aac_tables;
mod av1;
mod bits;
mod gopro;
mod h264;
mod hevc;
mod mp4;
#[cfg(test)]
mod tests;
mod video;

use mp4::{Movie, Sample, Track};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use video::{Unit, Video};

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub video_frames: usize,
    pub audio_frames: usize,
    pub seconds: f64,
    /// Bytes that could not be recognised and were left out.
    pub skipped_bytes: u64,
    /// Bytes at the end that were reserved for the recording but never written.
    pub empty_bytes: u64,
}

const NO_MATCH: &str = "The recording does not match the reference file. Record a new reference \
     clip with exactly the same recording settings (encoder, resolution, frame rate and audio) and \
     try again. If the settings were the same, the recording is too badly damaged.";
const OTHER_RATE: &str = "The reference file was recorded at another frame rate than this recording. \
     Set the camera to the same frame rate, record a new short clip and try again.";
const NEVER_WRITTEN: &str = "This file is empty. Space was reserved for the recording, but no video \
     was ever written to it, so there is nothing to recover.";
const UNSUPPORTED: &str = "This kind of recording is stored in a way that cannot be rebuilt yet.";
/// A cut-off unit larger than this is a chance match, not a picture.
const MAX_UNIT: u32 = 16 << 20;
/// How much of the reference to rehearse on.
const REHEARSAL: u64 = 64 << 20;

/// Rebuild `broken` into `output` using the settings of `reference`.
pub fn rebuild_index(broken: &Path, reference: &Path, output: &Path) -> Result<Report, String> {
    let movie = Movie::read(reference)?;
    let format = Format::new(&movie, reference)?;
    let (start, reserved) = media_range(broken)?;
    let unreadable = |e| format!("Could not read the recording: {e}");
    let end = without_empty_tail(broken, start, reserved).map_err(unreadable)?;
    if end == start {
        return Err(NEVER_WRITTEN.into());
    }
    let mut scan = Scan::new(broken, &format, end).map_err(unreadable)?;
    scan.run(start).map_err(unreadable)?;

    if scan.frames.is_empty() || scan.unread > (end - start) / 2 {
        return Err(NO_MATCH.into());
    }
    if format.labelled && scan.at_another_rate() {
        return Err(OTHER_RATE.into());
    }
    if let Some(usual) = format.video.uneven {
        scan.follow_sound(usual);
    }
    let report = Report {
        video_frames: scan.frames.len(),
        audio_frames: scan.sound.iter().map(Vec::len).sum(),
        seconds: scan.frames.iter().map(|f| f.duration as f64).sum::<f64>()
            / format.video.timescale as f64,
        skipped_bytes: scan.unread + scan.dropped,
        empty_bytes: reserved - end,
    };
    let written = write(broken, output, &movie, &format, scan);
    if let Err(e) = written {
        let _ = std::fs::remove_file(output);
        return Err(format!("Could not write the repaired file: {e}"));
    }
    Ok(report)
}

/// Decode some of a rebuilt file that lasts `seconds`. A reference with the
/// wrong settings can still produce an index, but the picture then fails to
/// decode. Damage also causes errors, but not everywhere, so if the start does
/// not decode, most of a set of samples from the whole recording must.
pub fn check_decodes(ffmpeg: &Path, file: &Path, seconds: f64) -> Result<(), String> {
    const SAMPLES: usize = 8;
    if decode_errors(ffmpeg, file, 0.0, &["-t", "5"])? <= 3 {
        return Ok(());
    }
    let mut clean = 0;
    for i in 0..SAMPLES {
        let from = seconds * i as f64 / SAMPLES as f64;
        clean += (decode_errors(ffmpeg, file, from, &["-frames:v", "12"])? == 0) as usize;
    }
    if clean * 2 > SAMPLES { Ok(()) } else { Err(NO_MATCH.into()) }
}

/// Lines of complaint when decoding a stretch that starts at the key frame before `from`.
fn decode_errors(ffmpeg: &Path, file: &Path, from: f64, length: &[&str]) -> Result<usize, String> {
    let result = crate::program::hidden(ffmpeg)
        .args(["-v", "error", "-noaccurate_seek", "-ss", &format!("{from:.3}"), "-i"])
        .arg(file)
        .args(["-map", "0:v:0"])
        .args(length)
        .args(["-fps_mode", "passthrough", "-f", "null", "-"])
        .output()
        .map_err(|e| format!("Failed to run FFmpeg: {e}"))?;
    // The null output rounds time stamps and then complains about its own rounding.
    let errors = String::from_utf8_lossy(&result.stderr).lines().filter(|l| !l.contains("monotonically")).count();
    Ok(if result.status.success() { errors } else { usize::MAX })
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

/// Power cuts leave space that was reserved but never written. Where the
/// recording ends if more than a little of its end is zeros.
fn without_empty_tail(broken: &Path, start: u64, end: u64) -> std::io::Result<u64> {
    let mut source = Source::open(broken)?;
    let mut at = end;
    while at > start {
        let from = at.saturating_sub(Source::BLOCK as u64).max(start);
        let block = source.at(from, (at - from) as usize)?;
        if let Some(last) = block.iter().rposition(|&b| b != 0) {
            let used = from + last as u64 + 1;
            return Ok(if end - used < 64 << 10 { end } else { used });
        }
        at = from;
    }
    Ok(start)
}

struct Format<'a> {
    video: &'a Track,
    units: Video,
    /// Sound tracks in the order the recorder writes them, with what is needed
    /// to measure their frames if they are AAC.
    audio: Vec<(&'a Track, Option<aac::Config>)>,
    /// Set when the sound is uncompressed.
    packets: Option<Packets>,
    /// How far to look past data of other tracks (text, camera motion). Zero if there are none.
    other_data: u64,
    /// The reference was written in a crash-safe layout, which the broken file
    /// was not: it would still have an index.
    crash_safe: bool,
    /// Every frame after the first has a GoPro label in front of it.
    labelled: bool,
}

/// Uncompressed sound has no structure to recognise, but recorders write it in
/// packets of one size, and only so many of them between two pictures.
#[derive(Debug, Clone, Copy)]
struct Packets {
    size: u32,
    in_a_row: usize,
}

impl<'a> Format<'a> {
    fn new(movie: &'a Movie, reference: &Path) -> Result<Self, String> {
        let video = movie
            .tracks
            .iter()
            .find(|t| &t.kind == b"vide")
            .ok_or("The reference file has no video in it.")?;
        if video.sizes.is_empty() || video.ticks == 0 {
            return Err("The reference file has no finished video in it. Record a few seconds and \
                 stop the recording normally."
                .into());
        }
        let mut source = Source::open(reference).map_err(|e| e.to_string())?;
        let units = Video::parse(video, source.at(video.first_offset, 4096).map_err(|e| e.to_string())?)?;
        let mut audio = Vec::new();
        for track in movie.tracks.iter().filter(|t| &t.kind == b"soun" && !t.sizes.is_empty()) {
            let config = match (&track.codec, track.fixed) {
                (b"mp4a", _) => Some(aac::Config::parse(&track.settings)?),
                (_, Some(_)) => None,
                _ => {
                    return Err("Only AAC and uncompressed (PCM) sound can be rebuilt. This \
                         reference uses another audio format."
                        .into())
                }
            };
            audio.push((track, config));
        }
        audio.sort_by_key(|(track, _)| track.first_offset);

        let known = |track: &Track| std::ptr::eq(track, video) || audio.iter().any(|(t, _)| std::ptr::eq(*t, track));
        let others: Vec<&Track> = movie.tracks.iter().filter(|t| !known(t) && t.sizes.len() > 1).collect();
        let gaps = gaps(movie);
        let longest = longest_run(&others, movie).max(gaps.iter().map(|gap| gap.1).max().unwrap_or(0));
        // Such recorders leave the small indexes they wrote along the way.
        let crash_safe = gaps.iter().any(|&(at, _)| source.at(at, 8).is_ok_and(|head| head.ends_with(b"moof")));
        let other_data = if longest == 0 { 0 } else { (longest * 4).max(64 << 10) };

        let labelled = std::iter::once(video).chain(audio.iter().map(|(track, _)| *track)).all(|track| {
            track.sizes.len() > 1 && track.offsets.iter().zip(&track.sizes).skip(1).take(8).all(|(&at, &size)| {
                let before = at.checked_sub(gopro::LABEL).and_then(|at| source.at(at, gopro::LABEL as usize).ok());
                before.and_then(gopro::label).is_some_and(|(_, labelled)| labelled == size)
            })
        });

        let uncompressed = audio.iter().filter(|(_, config)| config.is_none()).count();
        let packets = if uncompressed == 0 {
            None
        } else {
            if uncompressed < audio.len() || !others.is_empty() || matches!(units, Video::Av1(_)) {
                return Err(UNSUPPORTED.into());
            }
            Some(Packets::of(&audio, movie).ok_or(UNSUPPORTED)?)
        };
        // Any other data would pass for uncompressed sound.
        let other_data = if packets.is_some() { 0 } else { other_data };
        let format = Format { video, units, audio, packets, other_data, crash_safe, labelled };
        format.rehearse(reference)?;
        Ok(format)
    }

    /// Find the frames of the healthy file without using its index, then
    /// compare with the index. If they differ, this recorder does something
    /// unsupported, and it is better to say so than to produce noise.
    fn rehearse(&self, reference: &Path) -> Result<(), String> {
        let tracks = || std::iter::once(self.video).chain(self.audio.iter().map(|(track, _)| *track));
        let start = tracks().map(|t| t.first_offset).min().unwrap_or(0);
        let last = tracks().filter_map(|t| t.chunks.iter().map(|c| c.0 + c.1).max()).max().unwrap_or(0);
        let end = last.min(start + REHEARSAL);
        let mut scan = Scan::new(reference, self, end).map_err(|e| e.to_string())?;
        scan.run(start).map_err(|e| e.to_string())?;

        for (track, found) in tracks().zip(std::iter::once(&scan.frames).chain(&scan.sound)) {
            let (right, all) = if self.packets.is_some() && &track.kind == b"soun" {
                let inside = track.chunks.iter().filter(|c| c.0 + c.1 <= end);
                (found.iter().map(|f| f.size as u64).sum(), inside.map(|c| c.1).sum())
            } else {
                // A crash-safe file keeps its sound tracks in long blocks, which says
                // nothing about their order in a file that alternates between them.
                let any_track = self.crash_safe && &track.kind == b"soun";
                let found = if any_track { scan.sound.iter().flatten().collect() } else { found.iter().collect::<Vec<_>>() };
                let found: std::collections::HashSet<_> = found.iter().map(|f| (f.at, f.size)).collect();
                let inside = track.offsets.iter().zip(&track.sizes).filter(|(&at, &size)| at + size as u64 <= end);
                let (mut right, mut all) = (0u64, 0u64);
                for (&at, &size) in inside {
                    all += 1;
                    right += found.contains(&(at, size)) as u64;
                }
                (right, all)
            };
            if right * 20 < all * 19 {
                return Err(UNSUPPORTED.into());
            }
        }
        Ok(())
    }
}

/// Most bytes that `tracks` store in one stretch of the file.
fn longest_run(tracks: &[&Track], movie: &Movie) -> u64 {
    let mut chunks: Vec<(u64, u64, bool)> = movie
        .tracks
        .iter()
        .flat_map(|t| {
            let ours = tracks.iter().any(|o| std::ptr::eq(*o, t));
            t.chunks.iter().map(move |c| (c.0, c.1, ours))
        })
        .collect();
    chunks.sort_unstable();
    let (mut run, mut longest) = (0, 0);
    for (_, len, ours) in chunks {
        run = if ours { run + len } else { 0 };
        longest = longest.max(run);
    }
    longest
}

/// Offset and length of every stretch between frames that belongs to no track.
fn gaps(movie: &Movie) -> Vec<(u64, u64)> {
    let mut chunks: Vec<(u64, u64)> = movie.tracks.iter().flat_map(|t| t.chunks.iter().copied()).collect();
    chunks.sort_unstable();
    let ends = chunks.iter().map(|c| c.0 + c.1);
    ends.zip(chunks.iter().skip(1)).filter(|(end, next)| next.0 > *end).map(|(end, next)| (end, next.0 - end)).collect()
}

impl Packets {
    fn of(audio: &[(&Track, Option<aac::Config>)], movie: &Movie) -> Option<Packets> {
        let mut size = 0;
        for (track, _) in audio {
            // The last packet of a recording may be shorter.
            let (_, whole) = track.chunks.split_last()?;
            size = whole.iter().fold(size, |size, chunk| gcd(size, chunk.1 as i64));
        }
        let tracks: Vec<&Track> = audio.iter().map(|(track, _)| *track).collect();
        let most = longest_run(&tracks, movie) / size.max(1) as u64;
        // Smaller packets leave too many places where a picture might start.
        (256..1 << 24).contains(&size).then_some(Packets { size: size as u32, in_a_row: most as usize * 2 + 2 })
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
    /// A video unit that runs past the end of the file: the recording stopped
    /// here, or the length is damaged. True if it starts a new picture.
    CutOff(bool),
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
    /// Seconds of sound written before it.
    heard: f64,
}

struct Scan<'a> {
    format: &'a Format<'a>,
    here: Source,
    ahead: Source,
    end: u64,
    frames: Vec<Frame>,
    sound: Vec<Vec<Frame>>,
    /// Length of each sound track so far.
    played: Vec<u64>,
    /// Tracks of the uncompressed packets since the last picture.
    in_a_row: Vec<usize>,
    open: Option<Frame>,
    /// Bytes that were not recognised.
    unread: u64,
    /// Pictures that were recognised but need one that was lost.
    dropped: u64,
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
            played: vec![0; format.audio.len()],
            in_a_row: Vec::new(),
            open: None,
            unread: 0,
            dropped: 0,
            awaiting_key: true,
        })
    }

    fn run(&mut self, start: u64) -> std::io::Result<()> {
        if self.format.labelled {
            return self.run_labelled(start);
        }
        let mut at = start;
        while at < self.end {
            match self.find(at)? {
                Found::Video(unit, size) => {
                    self.in_a_row.clear();
                    self.add_unit(at, unit, size);
                    at += size as u64;
                    continue;
                }
                Found::Sound(size) => {
                    self.add_sound(at, size);
                    at += size as u64;
                    continue;
                }
                Found::CutOff(new_picture) => {
                    if !new_picture {
                        // Whatever part of this picture was written is unusable.
                        self.open = None;
                    }
                }
                Found::Nothing => {
                    if let Some(next) = self.after_other_data(at)? {
                        self.close_frame();
                        at = next;
                        continue;
                    }
                }
            }
            self.close_frame();
            at = self.forget_noise(at);
            if let Some(next) = self.resume_after(at)? {
                self.unread += next - at;
                self.awaiting_key = true;
                at = next;
            } else {
                // Nothing but a partly written frame, or damage, is left.
                if !matches!(self.find(at)?, Found::CutOff(_)) && self.end - at > self.tail() {
                    self.unread += self.end - at;
                }
                break;
            }
        }
        self.close_frame();
        Ok(())
    }

    /// Follow a GoPro camera's labels from one frame to the next.
    fn run_labelled(&mut self, start: u64) -> std::io::Result<()> {
        let mut at = self.next_label(start)?.unwrap_or(self.end);
        match self.first_picture(start, at)? {
            Some(picture) => self.add_picture(picture, (at - picture) as u32)?,
            None => self.unread += at - start,
        }
        while at < self.end {
            let item = self.label_at(at)?;
            if let Some((kind, size, next)) = item.filter(|item| item.2 <= self.end) {
                match kind {
                    gopro::Kind::Video => self.add_picture(at + gopro::LABEL, size)?,
                    gopro::Kind::Sound if !self.sound.is_empty() => self.add_sound(at + gopro::LABEL, size),
                    _ => {}
                }
                at = next;
                continue;
            }
            let Some(next) = self.next_label(at + 1)? else {
                // Nothing but a partly written frame, or damage, is left.
                if item.is_none() && self.end - at > gopro::LABEL {
                    self.unread += self.end - at;
                }
                break;
            };
            self.unread += next - at;
            self.awaiting_key = true;
            at = next;
        }
        Ok(())
    }

    /// The first picture has no label. It comes after a description of the
    /// camera, and ends where the first label is.
    fn first_picture(&mut self, start: u64, label: u64) -> std::io::Result<Option<u64>> {
        const ABOUT_CAMERA: u64 = 64 << 10;
        'search: for from in start..label.min(start + ABOUT_CAMERA) {
            let mut at = from;
            while at < label {
                match Self::unit_at(&mut self.here, self.format, label, at)? {
                    Some((_, size)) => at += size as u64,
                    None => continue 'search,
                }
            }
            if at == label {
                return Ok(Some(from));
            }
        }
        Ok(None)
    }

    /// Kind and length of what is labelled at `at`, and where the next label belongs.
    fn label_at(&mut self, at: u64) -> std::io::Result<Option<(gopro::Kind, u32, u64)>> {
        let room = self.end.saturating_sub(at).min(gopro::LABEL) as usize;
        let label = gopro::label(self.ahead.at(at, room)?);
        Ok(label.map(|(kind, size)| (kind, size, at + gopro::LABEL + size as u64)))
    }

    /// First position from `from` on where labels follow one another.
    fn next_label(&mut self, from: u64) -> std::io::Result<Option<u64>> {
        'search: for at in from..self.end {
            if self.here.at(at, 2)? != b"GP" {
                continue;
            }
            let mut next = at;
            for _ in 0..4 {
                match self.label_at(next)? {
                    Some((_, _, after)) if after <= self.end => next = after,
                    Some(_) if next > at => break,
                    _ => continue 'search,
                }
                if self.end - next < gopro::LABEL {
                    break;
                }
            }
            return Ok(Some(at));
        }
        Ok(None)
    }

    /// Add the whole picture of `size` bytes at `start`, unless it is damaged.
    fn add_picture(&mut self, start: u64, size: u32) -> std::io::Result<()> {
        let (mut at, end) = (start, start + size as u64);
        while at < end {
            match Self::unit_at(&mut self.here, self.format, end, at)? {
                Some((unit, size)) if at + size as u64 <= end => {
                    self.add_unit(at, unit, size);
                    at += size as u64;
                }
                _ => {
                    self.open = None;
                    self.unread += size as u64;
                    self.awaiting_key = true;
                    return Ok(());
                }
            }
        }
        self.close_frame();
        Ok(())
    }

    /// Anything closer than this to the end may be a partly written sound frame.
    fn tail(&self) -> u64 {
        match self.format.packets {
            Some(packets) => packets.size as u64 * (packets.in_a_row as u64 + 1),
            None => aac::MAX_FRAME as u64,
        }
    }

    /// Identify what starts at `at`, confirmed by something valid following it.
    fn find(&mut self, at: u64) -> std::io::Result<Found> {
        if let Some((unit, size)) = Self::unit_at(&mut self.here, self.format, self.end, at)? {
            let next = at + size as u64;
            if next > self.end {
                // Only a real picture can be cut off; anything else is a chance match.
                if size < MAX_UNIT && !self.sound_then_picture(at)? {
                    match unit {
                        Unit::Slice { first, .. } => return Ok(Found::CutOff(first)),
                        Unit::Hidden => return Ok(Found::CutOff(true)),
                        _ => {}
                    }
                }
            } else if self.confirmed(next)? {
                return Ok(Found::Video(unit, size));
            }
        }
        if let Some(packets) = self.format.packets {
            let sample = self.format.audio[0].0.fixed.unwrap_or(1) as u64;
            let size = (packets.size as u64).min((self.end - at) / sample * sample);
            let room = size > 0 && self.in_a_row.len() < packets.in_a_row;
            return Ok(if room { Found::Sound(size as u32) } else { Found::Nothing });
        }
        Ok(match Self::sound_at(&mut self.here, self.format, self.end, at)? {
            Some(size) if self.format.other_data == 0 || self.confirmed(at + size as u64)? => Found::Sound(size),
            _ => Found::Nothing,
        })
    }

    /// Whether what is at `at` can be sound because the recording carries on
    /// behind it. Sound sometimes looks like the start of a picture.
    fn sound_then_picture(&mut self, at: u64) -> std::io::Result<bool> {
        let (size, most) = match self.format.packets {
            Some(packets) => (packets.size, packets.in_a_row),
            None => match Self::sound_at(&mut self.here, self.format, self.end, at)? {
                Some(size) => return Ok(self.step(at + size as u64)?.is_some()),
                None => return Ok(false),
            },
        };
        for count in 1..=most as u64 {
            let next = at + count * size as u64;
            let picture = Self::unit_at(&mut self.ahead, self.format, self.end, next)?;
            if let Some((_, size)) = picture.filter(|(_, size)| next + *size as u64 <= self.end) {
                if self.confirmed(next + size as u64)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether something valid, or the end of the recording, is at `next`.
    fn confirmed(&mut self, next: u64) -> std::io::Result<bool> {
        Ok(self.end - next < self.tail()
            || Self::unit_at(&mut self.ahead, self.format, self.end, next)?.is_some()
            || self.step(next)?.is_some()
            || self.after_other_data(next)?.is_some())
    }

    /// Where the unit or sound at `at` ends, if there is one.
    fn step(&mut self, at: u64) -> std::io::Result<Option<u64>> {
        if let Some((_, size)) = Self::unit_at(&mut self.ahead, self.format, self.end, at)? {
            return Ok(Some(at + size as u64).filter(|&next| next <= self.end));
        }
        if let Some(packets) = self.format.packets {
            for count in 1..=packets.in_a_row as u64 {
                let next = at + count * packets.size as u64;
                if Self::unit_at(&mut self.ahead, self.format, self.end, next)?.is_some() {
                    return Ok(Some(next));
                }
            }
            return Ok(None);
        }
        Ok(Self::sound_at(&mut self.ahead, self.format, self.end, at)?.map(|size| at + size as u64))
    }

    /// One match can be chance; a run of them is not.
    fn run_of_four(&mut self, mut at: u64) -> std::io::Result<bool> {
        for _ in 0..4 {
            match self.step(at)? {
                Some(next) => at = next,
                None => return Ok(false),
            }
            if at == self.end {
                break;
            }
        }
        Ok(true)
    }

    /// Where video or sound carries on if `at` is the start of another track's data.
    fn after_other_data(&mut self, at: u64) -> std::io::Result<Option<u64>> {
        let limit = self.end.min(at + self.format.other_data);
        for next in at + 1..limit {
            if self.run_of_four(next)? {
                return Ok(Some(next));
            }
        }
        Ok(None)
    }

    fn unit_at(source: &mut Source, format: &Format, end: u64, at: u64) -> std::io::Result<Option<(Unit, u32)>> {
        let room = end.saturating_sub(at).min(video::HEAD as u64) as usize;
        Ok(format.units.unit(source.at(at, room)?))
    }

    fn sound_at(source: &mut Source, format: &Format, end: u64, at: u64) -> std::io::Result<Option<u32>> {
        let room = end.saturating_sub(at).min(aac::MAX_FRAME as u64) as usize;
        let data = source.at(at, room)?;
        let mut tried: Vec<&aac::Config> = Vec::new();
        for config in format.audio.iter().filter_map(|(_, config)| config.as_ref()) {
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
            Unit::Prefix | Unit::Hidden => true,
            Unit::Suffix => false,
        };
        if begins && self.open.is_some_and(|f| f.has_picture) {
            self.close_frame();
        }
        let duration = self.format.video.ticks;
        let heard = if self.sound.is_empty() { 0.0 } else { self.sound_seconds(0) };
        let frame = self.open.get_or_insert(Frame {
            at, size: 0, duration, key: false, reference: false, order: 0, has_picture: false, heard,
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
                self.dropped += frame.size as u64;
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
    fn add_sound(&mut self, at: u64, size: u32) {
        self.close_frame();
        let track = (0..self.sound.len())
            .min_by(|&a, &b| self.sound_seconds(a).total_cmp(&self.sound_seconds(b)))
            .unwrap_or(0);
        let description = self.format.audio[track].0;
        let duration = description.ticks * description.fixed.map_or(1, |bytes| size / bytes);
        if self.format.packets.is_some() {
            self.in_a_row.push(track);
        }
        self.played[track] += duration as u64;
        self.sound[track].push(Frame {
            at, size, duration, key: true, reference: false, order: 0, has_picture: false, heard: 0.0,
        });
    }

    /// Anything passes for uncompressed sound, so when the next picture does
    /// not turn up in time, what came since the last one was not sound.
    fn forget_noise(&mut self, at: u64) -> u64 {
        let mut from = at;
        for track in std::mem::take(&mut self.in_a_row) {
            if let Some(packet) = self.sound[track].pop() {
                self.played[track] -= packet.duration as u64;
                from = from.min(packet.at);
            }
        }
        from
    }

    fn sound_seconds(&self, track: usize) -> f64 {
        self.played[track] as f64 / self.format.audio[track].0.timescale as f64
    }

    /// First position after damage where a full picture starts again.
    fn resume_after(&mut self, from: u64) -> std::io::Result<Option<u64>> {
        for at in from + 1..self.end {
            let room = (self.end - at).min(video::HEAD as u64) as usize;
            let head = self.here.at(at, room)?;
            if !self.format.units.may_restart(head) {
                continue;
            }
            let starts = matches!(
                self.format.units.unit(head),
                Some((Unit::Slice { first: true, .. } | Unit::Prefix, _))
            );
            if starts && self.run_of_four(at)? {
                return Ok(Some(at));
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
                let silence = ((latest - end) * scale) as u32;
                frame.duration += silence;
                self.played[track] += silence as u64;
            }
        }
    }

    /// Whether the pictures, timed as in the reference, clearly last longer or
    /// shorter than the sound. Damage hides that, as it takes some of either.
    fn at_another_rate(&self) -> bool {
        if self.sound.is_empty() || self.unread + self.dropped > 0 || self.format.video.uneven.is_some() {
            return false;
        }
        let ticks: u64 = self.frames.iter().map(|f| f.duration as u64).sum();
        let (video, sound) = (ticks as f64 / self.format.video.timescale as f64, self.sound_seconds(0));
        sound > 0.0 && (video - sound).abs() > (sound * 0.02).max(0.5)
    }

    /// Recordings with an uneven frame rate lose the time of each picture with
    /// the index. The sound stored next to it still tells, to within a packet,
    /// so skip ahead by whole frames wherever the pictures fall behind it.
    fn follow_sound(&mut self, usual: u32) {
        let scale = self.format.video.timescale as f64;
        let mut steps: Vec<f64> =
            self.frames.windows(2).map(|f| f[1].heard - f[0].heard).filter(|&step| step > 0.0).collect();
        if steps.is_empty() || usual == 0 {
            return;
        }
        steps.sort_unstable_by(f64::total_cmp);
        let usual = usual as f64;
        let margin = steps[steps.len() / 2] * scale + usual;
        let start = self.frames[0].heard;
        let mut now = 0.0;
        for i in 1..self.frames.len() {
            let behind = (self.frames[i].heard - start) * scale - (now + usual);
            let duration = if behind > margin {
                usual + (behind / usual).floor() * usual
            } else if behind < -margin {
                (usual + behind).max(1.0).floor()
            } else {
                usual
            };
            self.frames[i - 1].duration = duration as u32;
            now += duration;
        }
        if let Some(last) = self.frames.last_mut() {
            last.duration = usual as u32;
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
    let ticks = format.video.uneven.unwrap_or(format.video.ticks).max(1);
    let delays = display_delays(&scan.frames, format.units.order_bits(), format.video.start / ticks);
    // Delays count frames, and frames need not all last equally long.
    let mut decoded: Vec<u64> = vec![0];
    for i in 0..scan.frames.len() + delays.iter().max().map_or(0, |&delay| delay as usize) {
        decoded.push(decoded[i] + scan.frames.get(i).map_or(ticks, |f| f.duration) as u64);
    }

    let mut pieces: Vec<(usize, usize, Frame)> = Vec::new();
    pieces.extend(scan.frames.iter().enumerate().map(|(i, f)| (0, i, *f)));
    for (track, frames) in scan.sound.iter().enumerate() {
        pieces.extend(frames.iter().enumerate().map(|(i, f)| (track + 1, i, *f)));
    }
    pieces.sort_unstable_by_key(|(_, _, frame)| frame.at);

    let mut out = BufWriter::with_capacity(1 << 20, File::create(output)?);
    out.write_all(if movie.quicktime {
        b"\0\0\0\x14ftypqt  \0\0\x02\0qt  \0\0\0\x0cfree\0\0\0\0"
    } else {
        b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41"
    })?;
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
            delay: if *track == 0 { (decoded[*i + delays[*i] as usize] - decoded[*i]) as u32 } else { 0 },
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
