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

/// One line per packet of one stream: dts, pts, duration, size, checksum.
fn packets(file: &Path, stream: &str) -> Vec<String> {
    let map = format!("0:{stream}");
    run(&["-i", file.to_str().unwrap(), "-map", &map, "-c", "copy", "-f", "framemd5", "-"])
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.replace(' ', ""))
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

fn concat(parts: &[&[&'static str]]) -> Vec<&'static str> {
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
    let hevc = ["-c:v", "libx265", "-x265-params", "log-level=none", "-pix_fmt", "yuv420p"];
    let reference = record(&dir, "ref.mp4", 1, VIDEO, &[], &hevc);

    let error = rebuild_index(&crash(&healthy, 1.0), &reference, &dir.path().join("out.mp4")).unwrap_err();

    assert!(error.contains("H.264"), "{error}");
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
        .and_then(|_| check_decodes(&ffmpeg(), &output));

    assert!(result.is_err());
}

#[test]
fn a_good_repair_passes_the_decode_check() {
    let dir = TempDir::new().unwrap();
    let healthy = record(&dir, "healthy.mp4", 3, VIDEO, &[], X264);
    let output = dir.path().join("out.mp4");
    rebuild_index(&crash(&healthy, 0.7), &healthy, &output).unwrap();

    assert_eq!(check_decodes(&ffmpeg(), &output), Ok(()));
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
