//! End-to-end tests: record something real with the bundled FFmpeg, lose the
//! index the way a crash does, rebuild it, and compare every packet (time
//! stamps, sizes and checksums) with the undamaged recording.
use super::*;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

const VIDEO: &str = "testsrc2=s=640x360:r=30";
const X264: &[&str] = &["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-g", "30"];
const AAC: &[&str] = &["-c:a", "aac", "-ar", "48000"];

fn ffmpeg() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
}

fn run(args: &[&str]) -> String {
    let out = Command::new(ffmpeg()).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// Record `seconds` of test picture plus one audio track per entry of `audio`.
fn record(dir: &TempDir, name: &str, seconds: u32, video: &str, audio: &[&str], codec: &[&str]) -> PathBuf {
    let path = dir.path().join(name);
    let length = seconds.to_string();
    let mut args = vec!["-f", "lavfi", "-t", &length, "-i", video];
    for source in audio {
        args.extend(["-f", "lavfi", "-t", &length, "-i", source]);
    }
    let maps: Vec<String> = (0..=audio.len()).map(|i| i.to_string()).collect();
    for map in &maps {
        args.extend(["-map", map]);
    }
    args.extend(codec);
    args.push(path.to_str().unwrap());
    run(&args);
    path
}

/// The recording as a crash leaves it: no index, media cut off after `keep`
/// (a fraction) of its data, and the media box still marked "size unknown".
fn crash(healthy: &Path, keep: f64) -> PathBuf {
    let mut data = std::fs::read(healthy).unwrap();
    let find = |name: &[u8]| data.windows(4).position(|w| w == name).unwrap() - 4;
    let mdat = find(b"mdat");
    let size = u32::from_be_bytes(data[mdat..mdat + 4].try_into().unwrap()) as usize;
    data.truncate(mdat + 8 + ((size - 8) as f64 * keep) as usize);
    data[mdat..mdat + 4].fill(0);
    let path = healthy.with_extension("broken.mp4");
    std::fs::write(&path, data).unwrap();
    path
}

/// One line per packet of one stream: dts, pts, duration, size, checksum, and
/// "F=0x0" when the packet is not a key frame. FFmpeg's hint that nothing
/// refers to a picture (0x10) is left out, as players do not need it.
fn packets(file: &Path, stream: &str) -> Vec<String> {
    let map = format!("0:{stream}");
    run(&["-i", file.to_str().unwrap(), "-map", &map, "-c", "copy", "-f", "framecrc", "-"])
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let line = l.replace(' ', "").replace("F=0x10", "F=0x0");
            line.split(',').enumerate().filter(|(i, f)| *i < 6 || f.starts_with("F=")).map(|(_, f)| f).collect::<Vec<_>>().join(",")
        })
        .collect()
}

/// Like assert_eq, but names the first packet that differs. How much of the
/// final sound frame is padding was recorded only in the lost index, so that
/// one packet may differ in length.
fn assert_same(got: &[String], want: &[String], stream: &str) {
    let without_length = |line: &String| {
        let mut fields: Vec<_> = line.split(',').collect();
        fields.remove(3);
        fields.join(",")
    };
    let last = want.len() - 1;
    if stream.starts_with('a') && got.len() == want.len() {
        assert_eq!(without_length(&got[last]), without_length(&want[last]), "{stream}: last packet");
        return assert_same(&got[..last], &want[..last], "v (all but the last sound packet)");
    }
    if let Some(i) = (0..got.len().max(want.len())).find(|&i| got.get(i) != want.get(i)) {
        panic!("{stream}: packet {i} of {}: got {:?}, want {:?}", want.len(), got.get(i), want.get(i));
    }
}

fn concat<'a>(parts: &[&[&'a str]]) -> Vec<&'a str> {
    parts.concat()
}

#[test]
fn rebuilds_every_packet_when_only_the_index_is_missing() {
    let dir = TempDir::new().unwrap();
    let audio = ["sine=f=440:b=4", "anoisesrc=c=pink:a=0.3"];
    let codec = concat(&[X264, AAC, &["-ac", "2"]]);
    let healthy = record(&dir, "healthy.mp4", 6, VIDEO, &audio, &codec);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec);
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    assert_eq!(report.video_frames, 180);
    assert_eq!(report.skipped_bytes, 0);
    for stream in ["v:0", "a:0", "a:1"] {
        assert_same(&packets(&output, stream), &packets(&healthy, stream), stream);
    }
}

#[test]
fn recovers_everything_written_before_the_crash() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X264, AAC, &["-ac", "2"]]);
    let audio = ["anoisesrc=c=pink:a=0.3"];
    let healthy = record(&dir, "healthy.mp4", 6, VIDEO, &audio, &codec);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 0.6), &reference, &output).unwrap();

    for stream in ["v:0", "a:0"] {
        let (got, want) = (packets(&output, stream), packets(&healthy, stream));
        assert!(got.len() > want.len() / 2, "{stream}: {} of {}", got.len(), want.len());
        assert_same(&got, &want[..got.len()], stream);
    }
}

#[test]
fn handles_mono_44100_audio_and_several_slices_per_frame() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X264, &["-x264-params", "slices=4", "-c:a", "aac", "-ar", "44100", "-ac", "1"]]);
    let audio = ["sine=f=300:b=2"];
    let healthy = record(&dir, "healthy.mp4", 5, VIDEO, &audio, &codec);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    for stream in ["v:0", "a:0"] {
        assert_same(&packets(&output, stream), &packets(&healthy, stream), stream);
    }
}

#[test]
fn handles_a_recording_without_sound() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 4, VIDEO, &[], X264);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &[], X264);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    assert_same(&packets(&output, "v:0"), &packets(&healthy, "v:0"), "v:0");
}

#[test]
fn skips_a_damaged_stretch_and_keeps_sound_in_step() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X264, AAC, &["-ac", "2"]]);
    let audio = ["anoisesrc=c=pink:a=0.3"];
    let healthy = record(&dir, "healthy.mp4", 8, VIDEO, &audio, &codec);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec);
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    let (from, len) = (data.len() / 2, data.len() / 20);
    data[from..from + len].fill(0xff);
    std::fs::write(&broken, data).unwrap();
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&broken, &reference, &output).unwrap();

    assert!(report.skipped_bytes >= len as u64);
    assert!(report.video_frames > 180, "{}", report.video_frames);
    let end = |stream: &str, rate: f64| {
        let last = packets(&output, stream).pop().unwrap();
        last.split(',').nth(1).unwrap().parse::<f64>().unwrap() / rate
    };
    let drift = end("v:0", 15360.0) - end("a:0", 48000.0);
    assert!(drift.abs() < 0.2, "sound is {drift:.3} s out of step");
}

#[test]
fn refuses_a_reference_in_a_codec_it_cannot_rebuild() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], X264);
    let reference = record(&dir, "ref.mp4", 1, VIDEO, &[], &["-c:v", "mpeg4"]);

    let error = rebuild_index(&crash(&healthy, 1.0), &reference, &dir.path().join("out.mp4")).unwrap_err();

    assert!(error.contains("H.264, HEVC and AV1"), "{error}");
}

#[test]
fn refuses_a_file_with_no_recording_in_it() {
    let dir = TempDir::new().unwrap();
    let reference = record(&dir, "ref.mp4", 1, VIDEO, &[], X264);
    let zeros = dir.path().join("zeros.mp4");
    std::fs::write(&zeros, vec![0u8; 2_000_000]).unwrap();

    let output = dir.path().join("out.mp4");
    assert!(rebuild_index(&zeros, &reference, &output).is_err());
    assert!(!output.exists());
}

#[test]
fn spots_a_reference_recorded_at_another_resolution() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], X264);
    let reference = record(&dir, "ref.mp4", 1, "testsrc2=s=1280x720:r=30", &[], X264);
    let output = dir.path().join("out.mp4");

    let result = rebuild_index(&crash(&healthy, 1.0), &reference, &output)
        .and_then(|report| check_decodes(&ffmpeg(), &output, report.seconds));

    assert!(result.is_err());
}

#[test]
fn a_good_repair_passes_the_decode_check() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], X264);
    let output = dir.path().join("out.mp4");
    let report = rebuild_index(&crash(&healthy, 0.7), &healthy, &output).unwrap();

    assert_eq!(check_decodes(&ffmpeg(), &output, report.seconds), Ok(()));
}

#[test]
fn reads_a_large_file_header_whose_size_was_never_filled_in() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 2, VIDEO, &[], X264);
    let short = std::fs::read(crash(&healthy, 1.0)).unwrap();
    // Same media behind the 16-byte header used for files over 4 GB.
    let media = short.windows(4).position(|w| w == b"mdat").unwrap() + 4;
    let mut data = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x01mdat\0\0\0\0\0\0\0\0".to_vec();
    data.extend(&short[media..]);
    let broken = dir.path().join("large.mp4");
    std::fs::write(&broken, data).unwrap();
    let output = dir.path().join("out.mp4");

    assert!(index_is_missing(&broken));
    rebuild_index(&broken, &healthy, &output).unwrap();

    assert_same(&packets(&output, "v:0"), &packets(&healthy, "v:0"), "v:0");
}

const PINK: &str = "anoisesrc=c=pink:a=0.3";
const X265: &[&str] = &["-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p"];
const AV1: &[&str] = &["-c:v", "libsvtav1", "-preset", "12", "-g", "30", "-pix_fmt", "yuv420p"];

/// Record, lose the index (keeping `keep` of the media), rebuild, and expect
/// every surviving packet back exactly.
fn comes_back(extension: &str, audio: &[&str], codec: &[&str], keep: f64) {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, &format!("healthy.{extension}"), 6, VIDEO, audio, codec);
    let reference = record(&dir, &format!("ref.{extension}"), 3, VIDEO, audio, codec);
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&crash(&healthy, keep), &reference, &output).unwrap();

    assert_eq!(report.skipped_bytes, 0);
    assert_eq!(check_decodes(&ffmpeg(), &output, report.seconds), Ok(()));
    let streams = (0..audio.len()).map(|i| format!("a:{i}")).chain(["v:0".to_string()]);
    for stream in streams {
        let (got, want) = (packets(&output, &stream), packets(&healthy, &stream));
        assert!(got.len() as f64 > want.len() as f64 * (keep - 0.15), "{stream}: {} of {}", got.len(), want.len());
        if keep == 1.0 {
            assert_same(&got, &want, &stream);
        } else {
            let whole = got.len() - 1;
            assert_same(&got[..whole], &want[..whole], &stream);
        }
    }
}

#[test]
fn rebuilds_hevc_with_reordered_frames() {
    let codec = concat(&[X265, &["-x265-params", "log-level=none:keyint=30:bframes=4"], AAC]);
    comes_back("mp4", &[PINK, "sine=f=440:b=4"], &codec, 1.0);
}

#[test]
fn rebuilds_10_bit_hevc_with_several_slices_cut_off_mid_recording() {
    let codec = concat(&[
        &X265[..4],
        &["-pix_fmt", "yuv420p10le", "-tag:v", "hvc1", "-x265-params", "log-level=none:keyint=30:slices=4"],
        AAC,
    ]);
    comes_back("mp4", &[PINK], &codec, 0.6);
}

#[test]
fn rebuilds_av1() {
    comes_back("mp4", &[PINK, "sine=f=440:b=4"], &concat(&[AV1, AAC]), 1.0);
}

#[test]
fn rebuilds_av1_cut_off_mid_recording() {
    comes_back("mp4", &[PINK], &concat(&[AV1, AAC]), 0.6);
}

#[test]
fn rebuilds_uncompressed_sound() {
    let codec = concat(&[X264, &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"]]);
    comes_back("mov", &[PINK], &codec, 1.0);
}

#[test]
fn rebuilds_two_uncompressed_tracks_cut_off_mid_recording() {
    let codec = concat(&[X264, &["-c:a", "pcm_s24le", "-ar", "48000", "-ac", "2"]]);
    comes_back("mov", &[PINK, "sine=f=440:b=4:r=48000"], &codec, 0.6);
}

/// A recording whose camera also writes a track this module knows nothing of.
fn record_with_notes(dir: &TempDir, name: &str, seconds: u32) -> PathBuf {
    let notes = dir.path().join(format!("{name}.srt"));
    let text: String = (0..seconds * 2)
        .map(|i| {
            let at = |half: u32| format!("00:00:{:02},{}00", half / 2, half % 2 * 5);
            let words: String = (0..40 + i * 37 % 300).map(|w| format!("{} ", (w * 7919 + i * 104_729) % 99_991)).collect();
            format!("{}\n{} --> {}\n{words}\n\n", i + 1, at(i), at(i + 1))
        })
        .collect();
    std::fs::write(&notes, text).unwrap();
    let (path, length) = (dir.path().join(name), seconds.to_string());
    let mut args = vec!["-f", "lavfi", "-t", &length, "-i", VIDEO, "-f", "lavfi", "-t", &length, "-i", PINK];
    args.extend(["-i", notes.to_str().unwrap(), "-map", "0", "-map", "1", "-map", "2", "-c:s", "mov_text"]);
    args.extend(concat(&[X264, AAC]));
    args.push(path.to_str().unwrap());
    run(&args);
    path
}

#[test]
fn steps_over_a_data_track_without_losing_frames() {
    let dir = TempDir::new().unwrap();
    let healthy = record_with_notes(&dir, "healthy.mp4", 6);
    let reference = record_with_notes(&dir, "ref.mp4", 3);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    for stream in ["v:0", "a:0"] {
        assert_same(&packets(&output, stream), &packets(&healthy, stream), stream);
    }
}

#[test]
fn ignores_empty_space_after_the_recording() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 4, VIDEO, &[PINK], &concat(&[X264, AAC]));
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    data.resize(data.len() * 4 + 3_000_000, 0);
    std::fs::write(&broken, data).unwrap();
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&broken, &healthy, &output).unwrap();

    assert_eq!(report.skipped_bytes, 0);
    assert_same(&packets(&output, "v:0"), &packets(&healthy, "v:0"), "v:0");
}

/// Repair a 6-second recording after `damage` has been done to its media.
fn repair_damaged(codec: &[&str], damage: impl Fn(&mut [u8])) -> Report {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 6, VIDEO, &[PINK], &concat(&[codec, AAC]));
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    let media = data.windows(4).position(|w| w == b"mdat").unwrap() + 4;
    damage(&mut data[media..]);
    std::fs::write(&broken, data).unwrap();
    let output = dir.path().join("out.mp4");
    let report = rebuild_index(&broken, &healthy, &output).unwrap();
    assert_eq!(check_decodes(&ffmpeg(), &output, report.seconds), Ok(()));
    report
}

#[test]
fn carries_on_after_a_frame_whose_length_was_damaged() {
    // The second unit now claims to be 15 MB long, far past the end of the file.
    let report = repair_damaged(X264, |media| {
        let first = u32::from_be_bytes(media[..4].try_into().unwrap()) as usize + 4;
        media[first + 1] = 0xf0;
    });
    assert!(report.video_frames >= 150, "{report:?}");
}

#[test]
fn repairs_a_recording_damaged_in_many_places() {
    let report = repair_damaged(X264, |media| {
        let step = media.len() / 9;
        (1..9).for_each(|i| media[i * step..i * step + 4096].fill(0));
    });
    assert!(report.video_frames > 20, "{report:?}");
}

#[test]
fn carries_on_after_damage_in_av1_and_hevc() {
    let hevc = concat(&[X265, &["-x265-params", "log-level=none:keyint=30"]]);
    for codec in [AV1, &hevc] {
        let report = repair_damaged(codec, |media| {
            let middle = media.len() / 2;
            media[middle..middle + 9000].fill(0x5a);
        });
        assert!((120..180).contains(&report.video_frames), "{codec:?}: {report:?}");
    }
}

#[test]
fn keeps_an_uneven_frame_rate_in_step_with_the_sound() {
    let dir = TempDir::new().unwrap();
    // Every second, a third of a second in which the screen did not change.
    let codec = concat(&[X264, &["-vf", "select='gte(mod(n,30),10)'", "-fps_mode", "vfr"], AAC]);
    let healthy = record(&dir, "healthy.mp4", 12, VIDEO, &[PINK], &codec);
    let reference = record(&dir, "ref.mp4", 2, VIDEO, &[PINK], &codec);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    let shown = |file: &Path| -> Vec<f64> {
        packets(file, "v:0").iter().map(|l| l.split(',').nth(2).unwrap().parse::<f64>().unwrap() / 15360.0).collect()
    };
    let (got, want) = (shown(&output), shown(&healthy));
    assert_eq!(got.len(), want.len());
    for i in 0..want.len() {
        let (got, want) = (got[i] - got[0], want[i] - want[0]);
        assert!((got - want).abs() < 0.1, "frame {i} is shown at {got:.3} s instead of {want:.3} s");
    }
}

#[test]
fn keeps_the_last_whole_frame_before_the_cut() {
    let dir = TempDir::new().unwrap();
    // Pictures big enough that the last one cannot pass for a sound frame.
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], &concat(&[X264, &["-bf", "0", "-qp", "8"]]));
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    data.truncate(data.len() - 20);
    std::fs::write(&broken, data).unwrap();

    let report = rebuild_index(&broken, &healthy, &dir.path().join("out.mp4")).unwrap();

    assert_eq!((report.video_frames, report.skipped_bytes), (89, 0));
}

#[test]
fn does_not_mistake_damage_for_a_wrong_reference() {
    for codec in [X264, AV1] {
        let report = repair_damaged(codec, |media| {
            let step = media.len() / 60;
            (3..18).for_each(|i| media[i * step + 11] ^= 0xff);
        });
        assert!(report.video_frames > 100, "{codec:?}: {report:?}");
    }
}

#[test]
fn spots_an_hevc_reference_recorded_at_another_resolution() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X265, &["-x265-params", "log-level=none:keyint=30"]]);
    let healthy = record(&dir, "healthy.mp4", 4, VIDEO, &[], &codec);
    let reference = record(&dir, "ref.mp4", 2, "testsrc2=s=1280x720:r=30", &[], &codec);
    let output = dir.path().join("out.mp4");

    let result = rebuild_index(&crash(&healthy, 1.0), &reference, &output)
        .and_then(|report| check_decodes(&ffmpeg(), &output, report.seconds));

    assert!(result.is_err());
}

#[test]
fn is_not_fooled_by_sound_that_looks_like_a_cut_off_picture() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X264, &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"]]);
    let healthy = record(&dir, "healthy.mov", 6, VIDEO, &[PINK], &codec);
    let broken = crash(&healthy, 1.0);
    let movie = Movie::read(&healthy).unwrap();
    let track = |kind: &[u8; 4]| movie.tracks.iter().find(|t| &t.kind == kind).unwrap();
    let mut data = std::fs::read(&broken).unwrap();
    // The start of a real picture that claims to be 15 MB long, where a sound packet begins.
    let picture = track(b"vide").offsets[40] as usize;
    let sound = track(b"soun").chunks[100].0 as usize;
    data.copy_within(picture..picture + 80, sound);
    data[sound..sound + 4].copy_from_slice(&[0, 0xf0, 0, 0]);
    std::fs::write(&broken, data).unwrap();

    let report = rebuild_index(&broken, &healthy, &dir.path().join("out.mp4")).unwrap();

    assert_eq!((report.video_frames, report.skipped_bytes), (180, 0));
}

#[test]
fn accepts_a_reference_in_the_crash_safe_format_of_newer_recorders() {
    let dir = TempDir::new().unwrap();
    // Such files hold a second of picture, then a second of each sound track.
    let audio = [PINK, "sine=f=440:b=4"];
    let codec = concat(&[X264, AAC]);
    let healthy = record(&dir, "healthy.mp4", 4, VIDEO, &audio, &codec);
    let hybrid = concat(&[&codec, &["-movflags", "hybrid_fragmented"]]);
    let reference = record(&dir, "ref.mp4", 4, VIDEO, &audio, &hybrid);
    let output = dir.path().join("out.mp4");

    rebuild_index(&crash(&healthy, 1.0), &reference, &output).unwrap();

    // FFmpeg leaves the start-up delay out of such a reference, so compare only sizes and checksums.
    let contents = |file: &Path, stream: &str| -> Vec<String> {
        packets(file, stream).iter().map(|l| l.split(',').skip(4).take(2).collect()).collect()
    };
    for stream in ["v:0", "a:0", "a:1"] {
        assert_eq!(contents(&output, stream), contents(&healthy, stream), "{stream}");
    }
}

fn boxed(name: &[u8], body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat()
}

/// Copy `boxes`, giving every sample a chunk of its own at the next of `offsets`.
fn one_sample_per_chunk(boxes: &[u8], offsets: &mut impl Iterator<Item = Vec<u32>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < boxes.len() {
        let size = mp4::be32(boxes, at).unwrap() as usize;
        let (name, body) = (&boxes[at + 4..at + 8], &boxes[at + 8..at + size]);
        out.extend(match name {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => boxed(name, &one_sample_per_chunk(body, offsets)),
            b"stsc" => boxed(name, &[0u32, 1, 1, 1, 1].map(u32::to_be_bytes).concat()),
            b"stco" => {
                let list = offsets.next().unwrap();
                let numbers = [0, list.len() as u32].into_iter().chain(list);
                boxed(name, &numbers.flat_map(u32::to_be_bytes).collect::<Vec<_>>())
            }
            _ => boxed(name, body),
        });
        at += size;
    }
    out
}

/// Store a recording the way GoPro cameras do: a label in front of every frame
/// but the first, whose label stays empty, and camera data in between.
fn as_gopro(recording: &Path) -> PathBuf {
    let movie = Movie::read(recording).unwrap();
    let data = std::fs::read(recording).unwrap();
    let mut items: Vec<(u64, u32, usize)> = Vec::new();
    for (i, track) in movie.tracks.iter().enumerate() {
        items.extend(track.offsets.iter().zip(&track.sizes).map(|(&at, &size)| (at, size, i)));
    }
    items.sort_unstable();
    let label = |kind: u8, size: u32| [&[b'G', b'P', kind, 0][..], &size.to_be_bytes(), &[0; 8]].concat();

    let mut media = [&b"GPRO\x2c\x01\0\0HD5.02"[..], &[0; 90]].concat();
    let head = boxed(b"ftyp", b"mp41\0\0\0\0mp41").len() as u32 + 8;
    let mut offsets = vec![Vec::new(); movie.tracks.len()];
    for (n, (at, size, track)) in items.into_iter().enumerate() {
        if n % 40 == 20 {
            media.extend(label(6, 3000));
            media.extend((0..3000u32).map(|i| (i * 7) as u8));
        }
        let first = media.len();
        media.extend(label(if &movie.tracks[track].kind == b"vide" { 0 } else { 4 }, size));
        if n == 0 {
            media[first..].fill(0);
        }
        offsets[track].push(head + media.len() as u32);
        media.extend(&data[at as usize..at as usize + size as usize]);
    }
    let (_, start, end) = mp4::top_level(recording).unwrap().into_iter().find(|b| &b.0 == b"moov").unwrap();
    let index = one_sample_per_chunk(&data[start as usize - 8..end as usize], &mut offsets.into_iter());
    let path = recording.with_extension("gopro.mp4");
    std::fs::write(&path, [boxed(b"ftyp", b"mp41\0\0\0\0mp41"), boxed(b"mdat", &media), index].concat()).unwrap();
    path
}

/// Lose the index of a GoPro recording after `keep` of it, and get every packet back.
fn gopro_comes_back(codec: &[&str], keep: f64) {
    let dir = TempDir::new().unwrap();
    let audio = ["anoisesrc=c=pink:a=0.3"];
    let codec = concat(&[codec, AAC, &["-ac", "2"]]);
    let healthy = as_gopro(&record(&dir, "healthy.mp4", 6, VIDEO, &audio, &codec));
    let reference = as_gopro(&record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec));
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&crash(&healthy, keep), &reference, &output).unwrap();

    assert_eq!(report.skipped_bytes, 0);
    for stream in ["v:0", "a:0"] {
        let (got, want) = (packets(&output, stream), packets(&healthy, stream));
        assert!(got.len() as f64 > want.len() as f64 * (keep - 0.1), "{stream}: {} of {}", got.len(), want.len());
        assert_same(&got, &want[..got.len()], stream);
    }
}

#[test]
fn rebuilds_a_gopro_recording() {
    gopro_comes_back(X264, 1.0);
}

#[test]
fn rebuilds_a_gopro_recording_cut_off_by_an_empty_battery() {
    gopro_comes_back(X264, 0.6);
}

#[test]
fn rebuilds_a_gopro_recording_in_hevc() {
    gopro_comes_back(&["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=none", "-tag:v", "hvc1", "-g", "30"], 1.0);
}

#[test]
fn carries_on_after_damage_in_a_gopro_recording() {
    let dir = TempDir::new().unwrap();
    let audio = ["anoisesrc=c=pink:a=0.3"];
    let codec = concat(&[X264, AAC, &["-ac", "2"]]);
    let healthy = as_gopro(&record(&dir, "healthy.mp4", 8, VIDEO, &audio, &codec));
    let reference = as_gopro(&record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec));
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    let (from, len) = (data.len() / 2, data.len() / 20);
    data[from..from + len].fill(0xff);
    std::fs::write(&broken, data).unwrap();
    let output = dir.path().join("out.mp4");

    let report = rebuild_index(&broken, &reference, &output).unwrap();

    assert!(report.video_frames > 180, "{report:?}");
    assert!(report.skipped_bytes >= len as u64, "{report:?}");
    assert!((report.seconds - 8.0).abs() < 0.5, "{report:?}");
    check_decodes(&ffmpeg(), &output, report.seconds).unwrap();
}

#[test]
fn refuses_a_gopro_reference_recorded_at_another_frame_rate() {
    let dir = TempDir::new().unwrap();
    let codec = concat(&[X264, AAC]);
    let audio = ["anoisesrc=c=pink:a=0.3"];
    let healthy = as_gopro(&record(&dir, "healthy.mp4", 15, "testsrc2=s=640x360:r=24", &audio, &codec));
    let reference = as_gopro(&record(&dir, "ref.mp4", 2, VIDEO, &audio, &codec));

    let error = rebuild_index(&crash(&healthy, 1.0), &reference, &dir.path().join("out.mp4")).unwrap_err();

    assert!(error.contains("frame rate"), "{error}");
}

#[test]
fn reports_how_much_of_the_file_was_never_written() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], X264);
    let broken = crash(&healthy, 1.0);
    let mut data = std::fs::read(&broken).unwrap();
    data.resize(data.len() + (3 << 20), 0);
    std::fs::write(&broken, data).unwrap();

    let report = rebuild_index(&broken, &healthy, &dir.path().join("out.mp4")).unwrap();

    assert_eq!(report.empty_bytes, 3 << 20);
    assert_eq!(report.video_frames, 90);
}

#[test]
fn says_so_when_nothing_was_ever_written() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 1, VIDEO, &[], X264);
    let broken = dir.path().join("empty.mp4");
    std::fs::write(&broken, [&b"\0\0\0\x08free\0\0\0\0mdat"[..], &vec![0; 2 << 20]].concat()).unwrap();

    let error = rebuild_index(&broken, &healthy, &dir.path().join("out.mp4")).unwrap_err();

    assert!(error.contains("empty"), "{error}");
}
