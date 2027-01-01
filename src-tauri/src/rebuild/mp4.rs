//! The parts of the MP4 container needed to borrow a healthy file's
//! description of its tracks and to write a new index.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const DAMAGED: &str = "The reference file could not be read. Use a recording that plays normally.";

pub fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// Contents of every child box called `name`.
fn children<'a>(data: &'a [u8], name: &[u8; 4]) -> Vec<&'a [u8]> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(size) = be32(data, at) {
        let size = size as usize;
        let Some(body) = data.get(at + 8..at + size) else { break };
        if &data[at + 4..at + 8] == name {
            found.push(body);
        }
        at += size;
    }
    found
}

fn descend<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| children(data, name).first().copied())
}

/// Top-level boxes: name, where the contents start, and where they end.
/// A size of zero (what a crash leaves behind) means "to the end of the file".
pub fn top_level(path: &Path) -> std::io::Result<Vec<([u8; 4], u64, u64)>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= len {
        let mut head = [0u8; 16];
        file.seek(SeekFrom::Start(at))?;
        let got = (len - at).min(16) as usize;
        file.read_exact(&mut head[..got])?;
        let (size, header) = match be32(&head, 0).unwrap_or(0) {
            0 => (len - at, 8),
            1 => match be64(&head, 8).unwrap_or(0) {
                0 => (len - at, 16),
                size => (size, 16),
            },
            size => (size as u64, 8),
        };
        let name = [head[4], head[5], head[6], head[7]];
        if size < header || !name.iter().all(|b| b.is_ascii_graphic() || *b == b' ' || *b == 0xa9) {
            break;
        }
        out.push((name, at + header, at.saturating_add(size).min(len)));
        at = at.saturating_add(size);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct Track {
    pub kind: [u8; 4],
    pub codec: [u8; 4],
    /// avcC or hvcC contents for video, AudioSpecificConfig for AAC sound.
    pub settings: Vec<u8>,
    pub timescale: u32,
    /// Ticks per sample, averaged when the rate is not constant.
    pub ticks: u32,
    /// The commonest length of a sample, when they differ.
    pub uneven: Option<u32>,
    /// Edit list entries before the last (initial silence), and the last one's start.
    lead_in: Vec<(u32, i32)>,
    pub start: u32,
    pub first_offset: u64,
    pub sizes: Vec<u32>,
    pub offsets: Vec<u64>,
    /// Offset and length of every run of samples stored together.
    pub chunks: Vec<(u64, u64)>,
    /// Bytes per sample of uncompressed sound, whose samples are all alike.
    pub fixed: Option<u32>,
    header: Vec<u8>,
    media_header: Vec<u8>,
    handler: Vec<u8>,
    media_info: Vec<Vec<u8>>,
    description: Vec<u8>,
}

pub struct Movie {
    header: Vec<u8>,
    timescale: u32,
    /// Written by something that follows QuickTime's rules instead of MP4's.
    pub quicktime: bool,
    pub tracks: Vec<Track>,
}

impl Movie {
    pub fn read(path: &Path) -> Result<Movie, String> {
        let boxes = top_level(path).map_err(|e| format!("Could not open the reference file: {e}"))?;
        let &(_, start, end) = boxes.iter().find(|b| &b.0 == b"moov").ok_or(DAMAGED)?;
        if end - start > 256 << 20 {
            return Err(DAMAGED.into());
        }
        let mut moov = vec![0; (end - start) as usize];
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        file.read_exact(&mut moov).map_err(|_| DAMAGED)?;
        let header = descend(&moov, &[b"mvhd"]).ok_or(DAMAGED)?.to_vec();
        let timescale = be32(&header, if header[0] == 1 { 20 } else { 12 }).ok_or(DAMAGED)?;
        let tracks = children(&moov, b"trak").into_iter().filter_map(Track::read).collect();
        let mut brand = [0; 4];
        if let Some(&(_, at, _)) = boxes.iter().find(|b| &b.0 == b"ftyp") {
            file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            file.read_exact(&mut brand).map_err(|_| DAMAGED)?;
        }
        Ok(Movie { header, timescale, quicktime: &brand == b"qt  ", tracks })
    }
}

impl Track {
    fn read(trak: &[u8]) -> Option<Track> {
        let media = descend(trak, &[b"mdia"])?;
        let info = descend(media, &[b"minf"])?;
        let table = descend(info, &[b"stbl"])?;
        let media_header = descend(media, &[b"mdhd"])?.to_vec();
        let handler = descend(media, &[b"hdlr"])?.to_vec();
        let description = descend(table, &[b"stsd"])?.to_vec();
        let codec: [u8; 4] = description.get(12..16)?.try_into().ok()?;
        let settings = match &codec {
            b"avc1" | b"avc3" => descend(description.get(16 + 78..)?, &[b"avcC"])?.to_vec(),
            b"hvc1" | b"hev1" => descend(description.get(16 + 78..)?, &[b"hvcC"])?.to_vec(),
            b"mp4a" => audio_settings(&description).unwrap_or_default(),
            _ => Vec::new(),
        };
        let timescale = be32(&media_header, if *media_header.first()? == 1 { 20 } else { 12 })?;

        let durations = descend(table, &[b"stts"])?;
        let runs: Vec<(u32, u32)> = (0..be32(durations, 4)? as usize)
            .map(|i| Some((be32(durations, 8 + i * 8)?, be32(durations, 12 + i * 8)?)))
            .collect::<Option<_>>()?;
        let samples: u64 = runs.iter().map(|r| r.0 as u64).sum();
        let total: u64 = runs.iter().map(|r| r.0 as u64 * r.1 as u64).sum();
        // The last sample is often a different length, so it does not count as a change of rate.
        let common = runs.iter().max_by_key(|r| r.0).map_or(0, |r| r.1);
        let steady = match runs.split_last() {
            Some((last, others)) => others.iter().all(|r| r.1 == common) && (last.1 == common || last.0 == 1),
            None => true,
        };
        let uneven = (!steady).then_some(common);
        let ticks = if steady { common } else { (total / samples.max(1)) as u32 };

        let mut edits: Vec<(u32, i32)> = descend(trak, &[b"edts", b"elst"])
            .filter(|list| list.first() == Some(&0))
            .and_then(|list| {
                (0..be32(list, 4)? as usize)
                    .map(|i| Some((be32(list, 8 + i * 12)?, be32(list, 12 + i * 12)? as i32)))
                    .collect()
            })
            .unwrap_or_default();
        let start = edits.pop().map_or(0, |edit| edit.1.max(0) as u32);
        edits.retain(|edit| edit.1 < 0);

        let (sizes, offsets, chunks) = samples_of(table)?;
        let channels = description.get(32..34).map_or(1, |c| u16::from_be_bytes([c[0], c[1]]) as u32);
        let uncompressed = matches!(
            &codec,
            b"sowt" | b"twos" | b"lpcm" | b"in24" | b"in32" | b"fl32" | b"fl64" | b"ipcm" | b"fpcm" | b"raw "
        );
        let fixed = sizes
            .first()
            .copied()
            .filter(|&size| uncompressed && ticks == 1 && size >= channels && sizes.iter().all(|&s| s == size));
        Some(Track {
            kind: handler.get(8..12)?.try_into().ok()?,
            codec,
            settings,
            timescale,
            ticks,
            uneven,
            lead_in: edits,
            start,
            first_offset: offsets.first().copied().unwrap_or(u64::MAX),
            sizes,
            offsets,
            chunks,
            fixed,
            header: descend(trak, &[b"tkhd"])?.to_vec(),
            media_header,
            handler,
            media_info: [b"vmhd", b"smhd", b"dinf"]
                .into_iter()
                .filter_map(|name| Some(boxed(name, descend(info, &[name])?)))
                .collect(),
            description,
        })
    }
}

/// AudioSpecificConfig from the esds box of an mp4a sample description.
fn audio_settings(description: &[u8]) -> Option<Vec<u8>> {
    let version = u16::from_be_bytes(description.get(24..26)?.try_into().ok()?);
    let extra = match version { 1 => 16, 2 => 36, _ => 0 };
    let children_at = description.get(16 + 28 + extra..)?;
    let esds = descend(children_at, &[b"esds"]).or_else(|| descend(children_at, &[b"wave", b"esds"]))?;
    let mut at = 4;
    loop {
        let tag = *esds.get(at)?;
        at += 1;
        let mut len = 0usize;
        loop {
            let byte = *esds.get(at)?;
            at += 1;
            len = len << 7 | (byte & 0x7f) as usize;
            if byte & 0x80 == 0 {
                break;
            }
        }
        match tag {
            3 => at += 3,
            4 => at += 13,
            5 => return Some(esds.get(at..at + len)?.to_vec()),
            _ => at += len,
        }
    }
}

type Samples = (Vec<u32>, Vec<u64>, Vec<(u64, u64)>);

/// Size and file offset of every sample in a healthy track, and its chunks.
fn samples_of(table: &[u8]) -> Option<Samples> {
    let sizes_box = descend(table, &[b"stsz"])?;
    let (fixed, count) = (be32(sizes_box, 4)?, be32(sizes_box, 8)? as usize);
    let sizes: Vec<u32> = if fixed > 0 {
        vec![fixed; count.min(10_000_000)]
    } else {
        (0..count).map(|i| be32(sizes_box, 12 + i * 4)).collect::<Option<_>>()?
    };
    let chunks: Vec<u64> = if let Some(list) = descend(table, &[b"stco"]) {
        (0..be32(list, 4)? as usize).map(|i| Some(be32(list, 8 + i * 4)? as u64)).collect::<Option<_>>()?
    } else {
        let list = descend(table, &[b"co64"])?;
        (0..be32(list, 4)? as usize).map(|i| be64(list, 8 + i * 8)).collect::<Option<_>>()?
    };
    let map = descend(table, &[b"stsc"])?;
    let runs: Vec<(u32, u32)> = (0..be32(map, 4)? as usize)
        .map(|i| Some((be32(map, 8 + i * 12)?, be32(map, 12 + i * 12)?)))
        .collect::<Option<_>>()?;
    let mut offsets = Vec::with_capacity(sizes.len());
    let mut stored = Vec::with_capacity(chunks.len());
    let mut run = 0;
    for (chunk, &start) in chunks.iter().enumerate() {
        while runs.get(run + 1).is_some_and(|next| next.0 as usize <= chunk + 1) {
            run += 1;
        }
        let mut at = start;
        for _ in 0..runs.get(run)?.1 {
            let Some(&size) = sizes.get(offsets.len()) else { break };
            offsets.push(at);
            at += size as u64;
        }
        stored.push((start, at - start));
    }
    (offsets.len() == sizes.len()).then_some((sizes, offsets, stored))
}

/// Where one recovered sample sits in the new file.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    pub duration: u32,
    /// Display time minus decode time.
    pub delay: u32,
    pub key: bool,
}

fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend((body.len() as u32 + 8).to_be_bytes());
    out.extend(name);
    out.extend(body);
    out
}

fn table(name: &[u8; 4], entries: &[Vec<u32>]) -> Vec<u8> {
    let mut body = vec![0; 4];
    body.extend((entries.len() as u32).to_be_bytes());
    body.extend(entries.iter().flatten().flat_map(|v| v.to_be_bytes()));
    boxed(name, &body)
}

/// Merge neighbouring (count, value) pairs that have the same value.
fn run_lengths(values: impl Iterator<Item = (u32, u32)>) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = Vec::new();
    for (count, value) in values.filter(|v| v.0 > 0) {
        match out.last_mut() {
            Some(run) if run[1] == value => run[0] += count,
            _ => out.push(vec![count, value]),
        }
    }
    out
}

/// Overwrite the duration in an mvhd, tkhd or mdhd box.
fn with_duration(header: &[u8], short_at: usize, long_at: usize, duration: u64) -> Vec<u8> {
    let mut out = header.to_vec();
    if out[0] == 1 {
        out[long_at..long_at + 8].copy_from_slice(&duration.to_be_bytes());
    } else {
        let clamped = duration.min(u32::MAX as u64) as u32;
        out[short_at..short_at + 4].copy_from_slice(&clamped.to_be_bytes());
    }
    out
}

/// Build the index for `tracks`, borrowing everything else from `movie`.
pub fn index(movie: &Movie, tracks: &[(&Track, Vec<Sample>)]) -> Vec<u8> {
    let mut longest = 0;
    let mut body = Vec::new();
    for (track, samples) in tracks {
        let media: u64 = samples.iter().map(|s| s.duration as u64).sum();
        // The edit list hides the encoder's start-up delay.
        let extra = samples.iter().map(|s| s.delay).min().unwrap_or(0);
        let start = track.start.max(extra);
        let to_movie = |t: u64| t * movie.timescale as u64 / track.timescale.max(1) as u64;
        let reordering = samples.iter().any(|s| s.delay > 0);
        let mut decoded = 0;
        let mut end = 0;
        for sample in samples {
            end = end.max(decoded + sample.delay as u64 + sample.duration as u64);
            decoded += sample.duration as u64;
        }
        let shown = to_movie(end.saturating_sub(start as u64));
        let lead_in: u64 = track.lead_in.iter().map(|e| e.0 as u64).sum();
        longest = longest.max(shown + lead_in);

        let mut edits: Vec<Vec<u32>> =
            track.lead_in.iter().map(|e| vec![e.0, e.1 as u32, 0x10000]).collect();
        edits.push(vec![shown.min(u32::MAX as u64) as u32, start, 0x10000]);

        // Uncompressed sound is indexed by the single sample, not by the packet.
        let count = |s: &Sample| track.fixed.map_or(1, |bytes| s.size / bytes);
        let mut chunks: Vec<(u64, u32)> = Vec::new();
        let mut next = 0;
        for sample in samples {
            match chunks.last_mut() {
                Some(chunk) if sample.offset == next => chunk.1 += count(sample),
                _ => chunks.push((sample.offset, count(sample))),
            }
            next = sample.offset + sample.size as u64;
        }
        let mut chunk_map: Vec<Vec<u32>> = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            if chunk_map.last().is_none_or(|last| last[1] != chunk.1) {
                chunk_map.push(vec![i as u32 + 1, chunk.1, 1]);
            }
        }

        let mut stbl = boxed(b"stsd", &track.description);
        stbl.extend(table(b"stts", &run_lengths(samples.iter().flat_map(|s| {
            // Any stretching falls on the packet's last sample.
            let others = count(s) - 1;
            let rest = others * if track.fixed.is_some() { track.ticks } else { 0 };
            [(others, track.ticks), (1, s.duration - rest)]
        }))));
        if reordering {
            let delays = run_lengths(samples.iter().map(|s| (1, s.delay)));
            stbl.extend(table(b"ctts", &delays));
        }
        if &track.kind == b"vide" {
            let keys: Vec<_> = (1u32..)
                .zip(samples)
                .filter(|(_, s)| s.key)
                .map(|(number, _)| vec![number])
                .collect();
            stbl.extend(table(b"stss", &keys));
        }
        stbl.extend(table(b"stsc", &chunk_map));
        let mut sizes = vec![0; 4];
        sizes.extend(track.fixed.unwrap_or(0).to_be_bytes());
        sizes.extend(samples.iter().map(count).sum::<u32>().to_be_bytes());
        if track.fixed.is_none() {
            sizes.extend(samples.iter().flat_map(|s| s.size.to_be_bytes()));
        }
        stbl.extend(boxed(b"stsz", &sizes));
        let offsets: Vec<_> = chunks.iter().map(|c| vec![(c.0 >> 32) as u32, c.0 as u32]).collect();
        stbl.extend(table(b"co64", &offsets));

        let mut minf = track.media_info.concat();
        minf.extend(boxed(b"stbl", &stbl));
        let mut mdia = boxed(b"mdhd", &with_duration(&track.media_header, 16, 24, media));
        mdia.extend(boxed(b"hdlr", &track.handler));
        mdia.extend(boxed(b"minf", &minf));
        let mut trak = boxed(b"tkhd", &with_duration(&track.header, 20, 28, shown + lead_in));
        trak.extend(boxed(b"edts", &table(b"elst", &edits)));
        trak.extend(boxed(b"mdia", &mdia));
        body.extend(boxed(b"trak", &trak));
    }
    let mut moov = boxed(b"mvhd", &with_duration(&movie.header, 16, 24, longest));
    moov.extend(body);
    boxed(b"moov", &moov)
}
