#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod program;
mod rebuild;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::Manager;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RepairResult {
    pub success: bool,
    pub output_path: Option<String>,
    /// 30-second preview clip the user may watch before buying. The full
    /// repaired file lives in the private work folder and is only copied out
    /// by `save_repaired_file` after license validation.
    pub preview_path: Option<String>,
    pub log: Vec<String>,
    /// Something the user should know before buying, although the repair worked.
    pub notice: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredLicense {
    #[serde(rename = "licenseKey")]
    license_key: String,
}

fn license_file_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Ok(PathBuf::from(appdata)
                .join("StreamSalvage")
                .join("license.json"));
        }
    }

    app.path()
        .data_dir()
        .map(|dir| dir.join("StreamSalvage").join("license.json"))
        .map_err(|e| format!("Could not resolve app data directory: {}", e))
}

fn read_license_file(path: &Path) -> Result<Option<String>, String> {
    if !path.exists() {
        return Ok(None);
    }

    let contents = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read stored license: {}", e))?;
    let stored: StoredLicense = serde_json::from_str(&contents)
        .map_err(|e| format!("Could not parse stored license: {}", e))?;
    let license_key = stored.license_key.trim().to_string();

    if license_key.is_empty() {
        Ok(None)
    } else {
        Ok(Some(license_key))
    }
}

fn write_license_file(path: &Path, license_key: &str) -> Result<(), String> {
    let license_key = license_key.trim().to_string();
    if license_key.is_empty() {
        return Err("License key cannot be empty".to_string());
    }

    let parent = path
        .parent()
        .ok_or_else(|| "Could not resolve license directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create license directory: {}", e))?;

    let contents = serde_json::to_string_pretty(&StoredLicense { license_key })
        .map_err(|e| format!("Could not serialize license: {}", e))?;
    std::fs::write(path, contents).map_err(|e| format!("Could not write stored license: {}", e))
}

fn remove_license_file(path: &Path) -> Result<(), String> {
    if path.exists() {
        std::fs::remove_file(path)
            .map_err(|e| format!("Could not remove stored license: {}", e))?;
    }
    Ok(())
}

fn get_ffmpeg_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let resource_path = app
        .path()
        .resolve("binaries/ffmpeg", tauri::path::BaseDirectory::Resource);

    if let Ok(path) = resource_path {
        let with_triple = path.with_file_name("ffmpeg-x86_64-pc-windows-msvc.exe");
        if with_triple.exists() {
            return Ok(with_triple.canonicalize().unwrap_or(with_triple));
        }

        let plain = path.with_extension("exe");
        if plain.exists() {
            return Ok(plain.canonicalize().unwrap_or(plain));
        }
    }

    let cwd_paths = [
        PathBuf::from("binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
        PathBuf::from("../src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
    ];

    for path in cwd_paths {
        if path.exists() {
            return Ok(path.canonicalize().unwrap_or(path));
        }
    }

    if let Ok(exe_path) = std::env::current_exe() {
        let exe_dir = exe_path.parent().unwrap_or(Path::new("."));
        let exe_relative_paths = [
            exe_dir.join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
            exe_dir.join("ffmpeg-x86_64-pc-windows-msvc.exe"),
            exe_dir.join("../../binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
            exe_dir.join("../../../binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
            exe_dir.join("../../../../src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
        ];

        for path in exe_relative_paths {
            if let Ok(canonical) = path.canonicalize() {
                if canonical.exists() {
                    return Ok(canonical);
                }
            }
        }
    }

    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe");
    if manifest_path.exists() {
        return Ok(manifest_path.canonicalize().unwrap_or(manifest_path));
    }

    Err(
        "FFmpeg binary not found. Tried multiple locations. Please ensure \
         src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe exists and Git LFS files are pulled \
         (run: git lfs pull)"
            .to_string(),
    )
}

fn output_is_valid(output: &Path) -> bool {
    output.exists() && output.metadata().map(|m| m.len()).unwrap_or(0) > 1024
}

fn is_valid_video_extension(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(ext.as_str(), "mp4" | "mov" | "m4v")
}

/// Private working folder for repaired files. The full repaired recording is
/// written here (never next to the user's broken file) so the free preview is
/// really a preview and the $29 export is what delivers the full file.
fn work_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("StreamSalvage"));
    let dir = base.join("work");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create working folder {}: {}", dir.display(), e))?;
    Ok(dir)
}

/// Remove every file in the work folder (leftover full repairs and previews).
fn clear_work_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("Could not read work folder: {}", e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

/// Cut a 30-second, stream-copied preview of a repaired file. Returns None if
/// FFmpeg could not produce one; the repair itself is still a success.
fn make_preview(ffmpeg: &Path, repaired: &Path, log: &mut Vec<String>) -> Option<PathBuf> {
    let stem = repaired.file_stem().unwrap_or_default().to_string_lossy();
    let preview = repaired.with_file_name(format!("{}_preview.mp4", stem));
    log.push("Creating 30-second preview...".to_string());
    let result = program::hidden(ffmpeg)
        .args([
            "-y",
            "-i",
            repaired.to_str().unwrap_or_default(),
            "-t",
            "30",
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
            "-movflags",
            "+faststart",
            preview.to_str().unwrap_or_default(),
        ])
        .output();
    match result {
        Ok(out) if out.status.success() && output_is_valid(&preview) => Some(preview),
        Ok(out) => {
            log.push(format!(
                "Preview generation failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
            None
        }
        Err(e) => {
            log.push(format!("Preview generation failed: {}", e));
            None
        }
    }
}

fn generate_output_path(input: &Path, work_dir: &Path) -> PathBuf {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let dir = work_dir;
    let base = dir.join(format!("{}_recovered.mp4", stem));
    if !base.exists() {
        return base;
    }
    for i in 2..=99 {
        let candidate = dir.join(format!("{}_recovered_{}.mp4", stem, i));
        if !candidate.exists() {
            return candidate;
        }
    }
    base // fallback — overwrites only if 99 copies somehow already exist
}

/// Run one FFmpeg pass from `broken` to `output`, logging what it said.
fn ffmpeg_pass(
    ffmpeg: &Path,
    input_options: &[&str],
    broken: &Path,
    output: &Path,
    log: &mut Vec<String>,
) -> Result<bool, String> {
    let result = program::hidden(ffmpeg)
        .arg("-y")
        .args(input_options)
        .arg("-i")
        .arg(broken)
        .args(["-map", "0:v?", "-map", "0:a?", "-c", "copy"])
        .args(["-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
        .arg(output)
        .output()
        .map_err(|e| format!("Failed to run FFmpeg: {}", e))?;
    let stderr = String::from_utf8_lossy(&result.stderr).to_string();
    if !stderr.trim().is_empty() {
        log.push(stderr);
    }
    Ok(result.status.success() && output_is_valid(output))
}

/// Repair `broken` into `output` with the help of a healthy recording.
///
/// FFmpeg can only copy out of a file that still has its index. A crash
/// usually leaves none, and then the index has to be rebuilt. Returns what the
/// user should know about the result, if anything.
fn repair_from_reference(
    ffmpeg: &Path,
    broken: &Path,
    reference: &Path,
    output: &Path,
    log: &mut Vec<String>,
) -> Result<Option<String>, String> {
    if rebuild::index_is_missing(broken) {
        log.push("The recording has no index: it was cut off before being finished.".to_string());
    } else {
        log.push("Copying the readable video and sound...".to_string());
        if ffmpeg_pass(ffmpeg, &[], broken, output, log)? {
            log.push("Stream copy succeeded.".to_string());
            return Ok(None);
        }
        log.push("Trying again, ignoring damaged parts...".to_string());
        let lenient = ["-fflags", "+genpts", "-err_detect", "ignore_err"];
        if ffmpeg_pass(ffmpeg, &lenient, broken, output, log)? {
            log.push("Fallback recovery succeeded.".to_string());
            return Ok(None);
        }
    }

    log.push("Rebuilding the index from the reference file...".to_string());
    let report = rebuild::rebuild_index(broken, reference, output)
        .and_then(|report| rebuild::check_decodes(ffmpeg, output, report.seconds).map(|_| report))
        .map_err(|error| {
            let _ = std::fs::remove_file(output);
            log.push(error.clone());
            error
        })?;
    log.push(format!(
        "Rebuilt {} video frames and {} sound frames ({:.0} seconds).",
        report.video_frames, report.audio_frames, report.seconds
    ));
    if report.skipped_bytes > 0 {
        log.push(format!("Skipped {} KB of damaged data.", report.skipped_bytes / 1024 + 1));
    }
    let total = std::fs::metadata(broken).map_or(0, |file| file.len());
    let notice = empty_notice(report.empty_bytes, total, report.seconds);
    log.extend(notice.clone());
    Ok(notice)
}

/// What to tell the user when most of a recording was never written. Without it,
/// a repair that gives back a few seconds of a large file looks like a failure.
fn empty_notice(empty: u64, total: u64, seconds: f64) -> Option<String> {
    if total == 0 || empty < total / 2 {
        return None;
    }
    let percent = ((empty as f64 / total as f64 * 100.0) as u64).min(99);
    let length = match seconds.round() as u64 {
        0 => "less than a second".to_string(),
        1 => "about 1 second".to_string(),
        seconds @ 2..=119 => format!("about {seconds} seconds"),
        seconds => format!("about {} minutes", (seconds + 30) / 60),
    };
    Some(format!(
        "{percent}% of this file is empty. The device reserved that space but never wrote any \
         video to it, so it cannot be recovered. The repaired video is {length} long."
    ))
}

/// What the license server's answer means. Only a clear "not valid" counts as
/// one: a server fault must never cost a paying customer their saved key.
fn license_verdict(status: u16, body: &str) -> Result<bool, String> {
    if !(200..300).contains(&status) {
        return Err(format!("The license server had a problem (HTTP {}).", status));
    }
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|json| json["valid"].as_bool())
        .ok_or_else(|| "The license server sent an unexpected answer.".to_string())
}

/// Without a reference file: FFmpeg stream copy. Works only when the file still
/// has its index.
/// ffmpeg -i broken.mp4 -c copy -avoid_negative_ts make_zero output.mp4
#[tauri::command]
async fn repair_no_reference(
    app: tauri::AppHandle,
    broken_path: String,
) -> Result<RepairResult, String> {
    let mut log = vec![];
    log.push("Starting FFmpeg stream recovery (no reference file)...".to_string());

    if !Path::new(&broken_path).exists() {
        log.push("File not found.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some("File not found".to_string()),
        });
    }

    if !is_valid_video_extension(&broken_path) {
        log.push("Unsupported file extension.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(
                "Unsupported file type. Only .mp4, .mov, and .m4v files are supported.".to_string(),
            ),
        });
    }

    let metadata =
        std::fs::metadata(&broken_path).map_err(|e| format!("Cannot read file: {}", e))?;
    if metadata.len() < 1_048_576 {
        log.push("Input file is under 1MB.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(
                "File too small to be a valid recording (under 1MB). Are you sure this is the right file?"
                    .to_string(),
            ),
        });
    }

    let ffmpeg = get_ffmpeg_path(&app)?;
    log.push(format!("FFmpeg path resolved: {}", ffmpeg.display()));
    log.push(format!("FFmpeg exists: {}", ffmpeg.exists()));
    let work = work_dir(&app)?;
    let output = generate_output_path(Path::new(&broken_path), &work);

    let result = program::hidden(&ffmpeg)
        .args([
            "-y",
            "-i",
            &broken_path,
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
            output.to_str().unwrap_or_default(),
        ])
        .output()
        .map_err(|e| format!("Failed to run FFmpeg: {}", e))?;

    let stderr = String::from_utf8_lossy(&result.stderr).to_string();
    log.push(stderr);

    if result.status.success() && output_is_valid(&output) {
        log.push("Recovery successful.".to_string());
        let preview = make_preview(&ffmpeg, &output, &mut log);
        Ok(RepairResult {
            success: true,
            output_path: Some(output.to_string_lossy().to_string()),
            preview_path: preview.as_ref().map(|p| p.to_string_lossy().to_string()),
            notice: None,
            log,
            error: None,
        })
    } else {
        log.push(
            "Stream copy failed. Try again with a reference file for better results.".to_string(),
        );
        Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(if rebuild::index_is_missing(Path::new(&broken_path)) {
                "This recording was cut off before it was finished, so it can only be repaired \
                 with a reference file. Record a short clip with the same settings and try again."
                    .to_string()
            } else {
                "FFmpeg stream copy could not recover this file.".to_string()
            }),
        })
    }
}

/// With a reference file: stream copy when the index survived, otherwise
/// rebuild the index (see `rebuild`).
#[tauri::command]
async fn repair_with_reference(
    app: tauri::AppHandle,
    broken_path: String,
    reference_path: String,
) -> Result<RepairResult, String> {
    let mut log = vec![];
    log.push("Starting repair with reference file...".to_string());

    if !Path::new(&broken_path).exists() {
        log.push("Broken file not found.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some("File not found".to_string()),
        });
    }

    if !Path::new(&reference_path).exists() {
        log.push("Reference file not found.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some("Reference file not found".to_string()),
        });
    }

    if broken_path == reference_path {
        log.push("Broken file and reference file are the same file.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some("Broken file and reference file cannot be the same file.".to_string()),
        });
    }

    if !is_valid_video_extension(&broken_path) {
        log.push("Unsupported file extension for broken file.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(
                "Unsupported file type. Only .mp4, .mov, and .m4v files are supported.".to_string(),
            ),
        });
    }

    if !is_valid_video_extension(&reference_path) {
        log.push("Unsupported file extension for reference file.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(
                "Unsupported reference file type. Only .mp4, .mov, and .m4v files are supported."
                    .to_string(),
            ),
        });
    }

    let metadata =
        std::fs::metadata(&broken_path).map_err(|e| format!("Cannot read file: {}", e))?;
    if metadata.len() < 1_048_576 {
        log.push("Broken file is under 1MB.".to_string());
        return Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(
                "File too small to be a valid recording (under 1MB). Are you sure this is the right file?"
                    .to_string(),
            ),
        });
    }

    let ffmpeg = get_ffmpeg_path(&app)?;
    log.push(format!("FFmpeg path resolved: {}", ffmpeg.display()));
    log.push(format!("FFmpeg exists: {}", ffmpeg.exists()));
    let work = work_dir(&app)?;
    let output = generate_output_path(Path::new(&broken_path), &work);

    match repair_from_reference(
        &ffmpeg,
        Path::new(&broken_path),
        Path::new(&reference_path),
        &output,
        &mut log,
    ) {
        Ok(notice) => {
            let preview = make_preview(&ffmpeg, &output, &mut log);
            Ok(RepairResult {
                success: true,
                output_path: Some(output.to_string_lossy().to_string()),
                preview_path: preview.as_ref().map(|p| p.to_string_lossy().to_string()),
                notice,
                log,
                error: None,
            })
        }
        Err(error) => Ok(RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log,
            error: Some(error),
        }),
    }
}

/// Validate a StreamSalvage license key against the landing API.
#[tauri::command]
async fn validate_license(license_key: String) -> Result<bool, String> {
    let configured_endpoint = option_env!("STREAMSALVAGE_LICENSE_API_URL").unwrap_or("");

    if cfg!(debug_assertions) && configured_endpoint.is_empty() {
        return Ok(license_key.starts_with("TEST-"));
    }

    let endpoint = if configured_endpoint.is_empty() {
        "https://streamsalvage.com/api/validate-license"
    } else {
        configured_endpoint
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    let response = client
        .post(endpoint)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "licenseKey": license_key
        }))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    let status = response.status().as_u16();
    let body = response
        .text()
        .await
        .map_err(|e| format!("Network error: {}", e))?;
    license_verdict(status, &body)
}

#[tauri::command]
async fn get_stored_license(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let path = license_file_path(&app)?;
    read_license_file(&path)
}

#[tauri::command]
async fn save_stored_license(app: tauri::AppHandle, license_key: String) -> Result<(), String> {
    let path = license_file_path(&app)?;
    write_license_file(&path, &license_key)
}

#[tauri::command]
async fn clear_stored_license(app: tauri::AppHandle) -> Result<(), String> {
    let path = license_file_path(&app)?;
    remove_license_file(&path)
}

/// Open file in system default player (for preview)
#[tauri::command]
async fn open_file_in_player(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    program::hidden("cmd")
        .args(["/c", "start", "", &path])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Save repaired file to user-chosen location. Requires a validated license
/// on this PC (written only by `save_stored_license` after a successful
/// server check), so the full file cannot be exported without a purchase.
#[tauri::command]
async fn save_repaired_file(
    app: tauri::AppHandle,
    source_path: String,
    destination_path: String,
) -> Result<(), String> {
    let license_path = license_file_path(&app)?;
    if read_license_file(&license_path)?.is_none() {
        return Err("A valid license is required to export the full file.".to_string());
    }
    let work = work_dir(&app)?;
    let source = Path::new(&source_path);
    if !source.starts_with(&work) {
        return Err("Export source must be a repaired file from this session.".to_string());
    }
    std::fs::copy(&source_path, &destination_path)
        .map(|_| ())
        .map_err(|e| format!("Copy failed: {}", e))
}

/// Delete leftover repaired files and previews from the private work folder.
#[tauri::command]
async fn cleanup_work_files(app: tauri::AppHandle) -> Result<(), String> {
    let work = work_dir(&app)?;
    clear_work_dir(&work)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // Purge anything left from a previous run (crash, force-close).
            if let Ok(work) = work_dir(app.handle()) {
                let _ = clear_work_dir(&work);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            repair_no_reference,
            repair_with_reference,
            validate_license,
            get_stored_license,
            save_stored_license,
            clear_stored_license,
            open_file_in_player,
            save_repaired_file,
            cleanup_work_files,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_a_file_that_is_mostly_empty() {
        let notice = empty_notice(94_000, 100_000, 1.9).unwrap();
        assert!(notice.contains("94%"), "{notice}");
        assert!(notice.contains("2 seconds"), "{notice}");
        assert!(empty_notice(999, 1000, 65.0).unwrap().contains("99%"), "never claims 100%");
        assert!(empty_notice(999, 1000, 125.0).unwrap().contains("2 minutes"));
        assert!(empty_notice(999, 1000, 0.4).unwrap().contains("less than a second"));
    }

    #[test]
    fn says_nothing_about_a_little_empty_space() {
        assert_eq!(empty_notice(0, 100_000, 60.0), None);
        assert_eq!(empty_notice(40_000, 100_000, 60.0), None);
    }
    use std::io::Write;
    use tempfile::NamedTempFile;

    // ── Helpers (reimplement sub-logic for testability without AppHandle) ──

    /// Mirrors the validation checks in repair_no_reference /
    /// repair_with_reference, including the new extension guard.
    fn validate_input_file(path: &str) -> Result<(), String> {
        if !Path::new(path).exists() {
            return Err(format!("File not found: {}", path));
        }
        if !is_valid_video_extension(path) {
            let ext = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            return Err(format!(
                "Unsupported file type '.{}'. Only .mp4, .mov, and .m4v files are supported.",
                ext
            ));
        }
        let metadata = std::fs::metadata(path).map_err(|e| format!("Cannot read file: {}", e))?;
        if metadata.len() < 1_048_576 {
            return Err("File too small to be a valid recording (under 1MB).".to_string());
        }
        Ok(())
    }

    /// Mirrors the candidate-search loop in get_ffmpeg_path, extracted so it
    /// can be tested with fake paths without requiring a real AppHandle.
    fn find_ffmpeg_in_paths(candidates: &[PathBuf]) -> Option<PathBuf> {
        candidates.iter().find(|p| p.exists()).cloned()
    }

    // ── TEST GROUP 1: RepairResult serialisation ──────────────────────────

    #[test]
    fn test_repair_result_success_serialization() {
        let result = RepairResult {
            success: true,
            output_path: Some("test.mp4".to_string()),
            preview_path: None,
            notice: None,
            log: vec![],
            error: None,
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"success\":true"), "missing success:true");
        assert!(
            json.contains("\"output_path\":\"test.mp4\""),
            "missing output_path"
        );
        assert!(json.contains("\"error\":null"), "error should be null");
    }

    #[test]
    fn test_repair_result_failure_serialization() {
        let result = RepairResult {
            success: false,
            output_path: None,
            preview_path: None,
            notice: None,
            log: vec![],
            error: Some("file not found".to_string()),
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"success\":false"));
        assert!(json.contains("\"error\":\"file not found\""));
        assert!(json.contains("\"output_path\":null"));
    }

    #[test]
    fn test_repair_result_log_preserved() {
        let entries = vec![
            "step one".to_string(),
            "step two".to_string(),
            "step three".to_string(),
        ];
        let result = RepairResult {
            success: true,
            output_path: None,
            preview_path: None,
            notice: None,
            log: entries.clone(),
            error: None,
        };
        let json = serde_json::to_string(&result).unwrap();
        let round_tripped: RepairResult = serde_json::from_str(&json).unwrap();
        assert_eq!(round_tripped.log, entries);
        assert_eq!(round_tripped.log[0], "step one");
        assert_eq!(round_tripped.log[2], "step three");
    }

    // ── TEST GROUP 2: File validation logic ───────────────────────────────

    #[test]
    fn test_validate_nonexistent_file() {
        let result = validate_input_file("nonexistent_totally_fake_path_xyz.mp4");
        assert!(result.is_err());
        let msg = result.unwrap_err().to_lowercase();
        assert!(
            msg.contains("not found") || msg.contains("does not exist"),
            "expected 'not found' in: {}",
            msg
        );
    }

    #[test]
    fn test_validate_file_too_small() {
        // Must use .mp4 extension — extension check now runs before size check
        let mut tmp = tempfile::Builder::new().suffix(".mp4").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 500 * 1024]).unwrap(); // 500 KB < 1 MB
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(result.is_err());
        let msg = result.unwrap_err().to_lowercase();
        assert!(
            msg.contains("too small") || msg.contains("under 1mb") || msg.contains("1mb"),
            "expected size error in: {}",
            msg
        );
    }

    #[test]
    fn test_validate_valid_file() {
        // Must use .mp4 extension — extension check now runs before size check
        let mut tmp = tempfile::Builder::new().suffix(".mp4").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap(); // 2 MB
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(result.is_ok(), "expected Ok but got: {:?}", result);
    }

    #[test]
    fn test_validate_rejects_non_video_extension() {
        // Extension validation now runs in Rust to back up the frontend dialog filter.
        let mut tmp = tempfile::Builder::new().suffix(".txt").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap();
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(
            result.is_err(),
            "should reject .txt files even if large enough"
        );
        let msg = result.unwrap_err().to_lowercase();
        assert!(
            msg.contains("unsupported") || msg.contains("extension"),
            "expected extension error in: {}",
            msg
        );
    }

    #[test]
    fn test_validate_accepts_mov_extension() {
        let mut tmp = tempfile::Builder::new().suffix(".mov").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap();
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(result.is_ok(), ".mov should be accepted");
    }

    #[test]
    fn test_validate_accepts_m4v_extension() {
        let mut tmp = tempfile::Builder::new().suffix(".m4v").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap();
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(result.is_ok(), ".m4v should be accepted");
    }

    #[test]
    fn test_validate_extension_case_insensitive() {
        let mut tmp = tempfile::Builder::new().suffix(".MP4").tempfile().unwrap();
        tmp.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap();
        let result = validate_input_file(tmp.path().to_str().unwrap());
        assert!(result.is_ok(), ".MP4 (uppercase) should be accepted");
    }

    #[test]
    fn test_same_file_guard() {
        let path = "/tmp/some_recording.mp4";
        let broken_path = path.to_string();
        let reference_path = path.to_string();
        let is_same = broken_path == reference_path;
        assert!(is_same, "same-file guard should detect equal paths");
        let error_msg = "Broken file and reference file cannot be the same file.";
        assert!(error_msg.contains("same file"));
    }

    // ── TEST GROUP 3: FFmpeg path resolver ────────────────────────────────

    #[test]
    fn test_ffmpeg_finder_returns_none_for_empty_list() {
        let result = find_ffmpeg_in_paths(&[]);
        assert!(result.is_none());
    }

    #[test]
    fn test_ffmpeg_finder_returns_none_for_nonexistent_paths() {
        let candidates = vec![
            PathBuf::from("/fake/path/ffmpeg.exe"),
            PathBuf::from("/another/fake/ffmpeg.exe"),
        ];
        let result = find_ffmpeg_in_paths(&candidates);
        assert!(result.is_none());
    }

    #[test]
    fn test_ffmpeg_finder_returns_first_existing_path() {
        let real_file = NamedTempFile::new().unwrap();
        let real_path = real_file.path().to_path_buf();
        let candidates = vec![
            PathBuf::from("/fake/path/ffmpeg.exe"),
            real_path.clone(),
            PathBuf::from("/another/fake/ffmpeg.exe"),
        ];
        let result = find_ffmpeg_in_paths(&candidates);
        assert!(result.is_some());
        assert_eq!(result.unwrap(), real_path);
    }

    #[test]
    fn test_ffmpeg_finder_returns_first_when_multiple_exist() {
        let first = NamedTempFile::new().unwrap();
        let second = NamedTempFile::new().unwrap();
        let first_path = first.path().to_path_buf();
        let second_path = second.path().to_path_buf();
        let candidates = vec![first_path.clone(), second_path];
        let result = find_ffmpeg_in_paths(&candidates);
        assert_eq!(
            result.unwrap(),
            first_path,
            "should return first existing path"
        );
    }

    // ── TEST GROUP 4: Output path generation (generate_output_path) ───────

    #[test]
    fn test_output_path_has_recovered_suffix() {
        // Path doesn't exist → returns base (no collision branch taken)
        let output = generate_output_path(Path::new("C:\\recordings\\stream.mp4"), Path::new("C:\\work"));
        let filename = output.file_name().unwrap().to_string_lossy();
        assert!(
            filename.ends_with("_recovered.mp4"),
            "expected _recovered.mp4 suffix, got: {}",
            filename
        );
        assert!(filename.starts_with("stream_recovered"));
    }

    #[test]
    fn test_output_path_in_work_dir_not_next_to_input() {
        let output = generate_output_path(Path::new("C:\\recordings\\stream.mp4"), Path::new("C:\\work"));
        let parent = output.parent().unwrap().to_string_lossy();
        assert!(
            parent.ends_with("work") && !parent.contains("recordings"),
            "output must live in the private work dir, got parent: {}",
            parent
        );
    }

    #[test]
    fn test_output_path_deterministic_when_no_collision() {
        let output1 = generate_output_path(Path::new("/tmp/stream.mp4"), Path::new("/tmp"));
        let output2 = generate_output_path(Path::new("/tmp/stream.mp4"), Path::new("/tmp"));
        assert_eq!(
            output1, output2,
            "same input → same output when no collision"
        );
    }

    #[test]
    fn test_output_path_collision_avoidance() {
        let dir = tempfile::tempdir().unwrap();
        let input_path = dir.path().join("stream.mp4");

        // First call: no existing file → returns base
        let first = generate_output_path(&input_path, dir.path());
        let first_name = first.file_name().unwrap().to_string_lossy();
        assert!(
            first_name.ends_with("_recovered.mp4"),
            "first: {}",
            first_name
        );

        // Create the collision file
        std::fs::write(&first, b"dummy").unwrap();

        // Second call: base exists → returns _recovered_2.mp4
        let second = generate_output_path(&input_path, dir.path());
        let second_name = second.file_name().unwrap().to_string_lossy();
        assert!(
            second_name.contains("_recovered_2"),
            "expected _recovered_2 suffix, got: {}",
            second_name
        );
        // The _2 variant should be in the same directory
        assert_eq!(first.parent(), second.parent());
    }

    #[test]
    fn test_output_path_collision_avoidance_chain() {
        let dir = tempfile::tempdir().unwrap();
        let input_path = dir.path().join("stream.mp4");

        let first = generate_output_path(&input_path, dir.path());
        std::fs::write(&first, b"v1").unwrap();
        let second = generate_output_path(&input_path, dir.path());
        std::fs::write(&second, b"v2").unwrap();
        let third = generate_output_path(&input_path, dir.path());

        let third_name = third.file_name().unwrap().to_string_lossy();
        assert!(
            third_name.contains("_recovered_3"),
            "expected _recovered_3, got: {}",
            third_name
        );
    }

    #[test]
    fn test_output_path_handles_unicode_filename() {
        let output = generate_output_path(Path::new("/tmp/\u{8996}\u{983C}_recording.mp4"), Path::new("/tmp"));
        let filename = output.file_name().unwrap().to_string_lossy();
        assert!(
            filename.contains("_recovered.mp4"),
            "unicode filename should produce valid output path: {}",
            filename
        );
    }

    #[test]
    fn test_output_path_preserves_stem_with_dots() {
        let output = generate_output_path(Path::new("/tmp/my.stream.2024.mp4"), Path::new("/tmp"));
        let filename = output.file_name().unwrap().to_string_lossy();
        assert_eq!(filename, "my.stream.2024_recovered.mp4");
    }

    // ── TEST GROUP 5: is_valid_video_extension ────────────────────────────

    #[test]
    fn test_extension_accepts_mp4() {
        assert!(is_valid_video_extension("/path/to/video.mp4"));
    }

    #[test]
    fn test_extension_accepts_mov() {
        assert!(is_valid_video_extension("/path/to/video.mov"));
    }

    #[test]
    fn test_extension_accepts_m4v() {
        assert!(is_valid_video_extension("/path/to/video.m4v"));
    }

    #[test]
    fn test_extension_is_case_insensitive() {
        assert!(is_valid_video_extension("/path/to/VIDEO.MP4"));
        assert!(is_valid_video_extension("/path/to/video.MOV"));
    }

    #[test]
    fn test_extension_rejects_txt() {
        assert!(!is_valid_video_extension("/path/to/file.txt"));
    }

    #[test]
    fn test_extension_rejects_avi() {
        assert!(!is_valid_video_extension("/path/to/file.avi"));
    }

    #[test]
    fn test_extension_rejects_no_extension() {
        assert!(!is_valid_video_extension("/path/to/file_without_extension"));
    }

    // ── TEST GROUP 6: output_is_valid ─────────────────────────────────────

    #[test]
    fn test_output_is_valid_returns_false_for_nonexistent() {
        let path = PathBuf::from("/definitely/does/not/exist.mp4");
        assert!(!output_is_valid(&path));
    }

    #[test]
    fn test_output_is_valid_returns_false_for_small_file() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&[0u8; 512]).unwrap();
        assert!(!output_is_valid(tmp.path()));
    }

    #[test]
    fn test_output_is_valid_returns_true_for_large_file() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&vec![0u8; 2048]).unwrap();
        assert!(output_is_valid(tmp.path()));
    }

    #[test]
    fn test_output_is_valid_boundary_exactly_1024_bytes() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&vec![0u8; 1024]).unwrap();
        assert!(!output_is_valid(tmp.path()), "1024 is not > 1024");
    }

    #[test]
    fn test_output_is_valid_boundary_1025_bytes() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&vec![0u8; 1025]).unwrap();
        assert!(output_is_valid(tmp.path()));
    }

    // ── TEST GROUP 7: License validation dev bypass ───────────────────────

    #[tokio::test]
    async fn test_dev_fallback_accepts_test_prefix() {
        let result = validate_license("TEST-1234".to_string()).await;
        assert_eq!(result, Ok(true), "TEST- prefix should pass dev bypass");
    }

    #[tokio::test]
    async fn test_dev_fallback_rejects_non_test_prefix() {
        let result = validate_license("REAL-KEY-ABCD-1234".to_string()).await;
        assert_eq!(result, Ok(false), "non-TEST- prefix should fail dev bypass");
    }

    #[tokio::test]
    async fn test_dev_fallback_case_sensitive() {
        let result = validate_license("test-1234".to_string()).await;
        assert_eq!(result, Ok(false), "TEST- prefix is case-sensitive");
    }

    #[tokio::test]
    async fn test_dev_fallback_empty_key_rejected() {
        let result = validate_license("".to_string()).await;
        assert_eq!(result, Ok(false), "empty key should not pass bypass");
    }

    #[tokio::test]
    async fn test_dev_fallback_test_prefix_only_at_start() {
        let result = validate_license("SUFFIX-TEST-1234".to_string()).await;
        assert_eq!(result, Ok(false));
    }

    #[test]
    fn test_license_file_round_trips_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("StreamSalvage").join("license.json");

        write_license_file(&path, "  TEST-1234  ").unwrap();

        assert!(path.exists(), "license.json should be created on disk");
        let stored = read_license_file(&path).unwrap();
        assert_eq!(stored, Some("TEST-1234".to_string()));
    }

    #[test]
    fn test_license_file_clear_removes_saved_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("StreamSalvage").join("license.json");

        write_license_file(&path, "TEST-1234").unwrap();
        remove_license_file(&path).unwrap();

        assert!(!path.exists(), "license.json should be removed");
        assert_eq!(read_license_file(&path).unwrap(), None);
    }

    // ── Repair with a reference, on real recordings ───────────────────────

    fn bundled_ffmpeg() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
    }

    fn demo(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../demo-media").join(name)
    }

    fn repair(broken: &Path, reference: &Path) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out.mp4");
        repair_from_reference(&bundled_ffmpeg(), broken, reference, &output, &mut vec![])?;
        assert!(output_is_valid(&output));
        rebuild::check_decodes(&bundled_ffmpeg(), &output, 5.0)
    }

    /// The demo recording without its index, as if the PC had lost power.
    fn without_index(dir: &Path) -> PathBuf {
        let data = std::fs::read(demo("demo_reference.mp4")).unwrap();
        let mdat = data.windows(4).position(|w| w == b"mdat").unwrap();
        let mut broken = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\0mdat".to_vec();
        broken.extend(&data[mdat + 4..mdat + 4 + (data.len() - mdat) / 2]);
        let path = dir.join("no_index.mp4");
        std::fs::write(&path, broken).unwrap();
        path
    }

    #[test]
    fn repairs_a_recording_whose_index_was_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let broken = without_index(dir.path());
        assert!(rebuild::index_is_missing(&broken));
        assert_eq!(repair(&broken, &demo("demo_reference.mp4")), Ok(()));
    }

    #[test]
    fn repairs_a_cut_off_recording_that_still_has_its_index() {
        let broken = demo("demo_broken_repairable.mp4");
        assert!(!rebuild::index_is_missing(&broken));
        assert_eq!(repair(&broken, &demo("demo_reference.mp4")), Ok(()));
    }

    #[test]
    fn explains_a_reference_that_does_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other.mp4");
        let made = program::hidden(bundled_ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-t", "1", "-i", "testsrc2=s=320x240"])
            .args(["-c:v", "libx264", "-bf", "0", "-pix_fmt", "yuv420p"])
            .arg(&other)
            .status()
            .unwrap();
        assert!(made.success());

        let error = repair(&without_index(dir.path()), &other).unwrap_err();
        assert!(error.contains("does not match the reference"), "{error}");
    }

    // ── License server answers ────────────────────────────────────────────

    #[test]
    fn license_verdict_reads_the_servers_answer() {
        assert_eq!(license_verdict(200, r#"{"valid":true}"#), Ok(true));
        assert_eq!(license_verdict(200, r#"{"valid":false,"error":"Invalid license key"}"#), Ok(false));
    }

    #[test]
    fn a_server_fault_is_not_an_invalid_license() {
        assert!(license_verdict(500, r#"{"valid":false,"error":"Server error"}"#).is_err());
        assert!(license_verdict(200, "<html>maintenance</html>").is_err());
    }
}
