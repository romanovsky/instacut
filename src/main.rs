use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local};
use clap::Parser;
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use tempfile::TempDir;
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Parser, Debug)]
#[command(
    name = "instacut",
    about = "Extract 2s highlight clips around Insta360 Studio keyframes and stitch into one MP4."
)]
struct Args {
    /// Input .mp4 (exported from Studio) or .insv file (taken from --project if omitted)
    #[arg(required_unless_present_any = ["list_projects", "project"])]
    video: Option<PathBuf>,

    /// Path to .insprj or .insproj file (auto-detected if omitted)
    #[arg(short, long)]
    project: Option<PathBuf>,

    /// Output .mp4 path (default: <video>_highlights.mp4)
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Seconds before highlight
    #[arg(long, default_value_t = 1.0)]
    pre: f64,

    /// Seconds after highlight
    #[arg(long, default_value_t = 1.0)]
    post: f64,

    /// Apply ffmpeg v360 flat reprojection using keyframe camera angles
    #[arg(long, default_value_t = false)]
    reproject_360: bool,

    /// Target video bitrate
    #[arg(long, default_value = "45M")]
    bitrate: String,

    /// Only print parsed keyframes and exit
    #[arg(long, default_value_t = false)]
    inspect: bool,

    /// Update the .insproj timeline in-place with highlight cuts (for exporting in Insta360 Studio)
    #[arg(long, default_value_t = false)]
    cut_project: bool,

    /// Open the project in Insta360 Studio after updating it
    #[arg(long, default_value_t = false)]
    open_studio: bool,

    /// List the 10 most recently modified Insta360 Studio projects and exit
    #[arg(long, default_value_t = false)]
    list_projects: bool,
}

struct StudioProject {
    modified: SystemTime,
    name: String,
    path: PathBuf,
}

#[derive(Debug, Clone)]
struct HighlightKeyframe {
    timestamp_sec: f64,
    yaw: f64,
    pitch: f64,
    roll: f64,
    fov: f64,
}

#[derive(Debug, Clone)]
struct Segment {
    start: f64,
    end: f64,
    keyframe: HighlightKeyframe,
}

/// One source video together with the keyframes that belong to it.
#[derive(Debug, Clone)]
struct ClipSource {
    video: PathBuf,
    keyframes: Vec<HighlightKeyframe>,
}

fn dedupe_keyframes(mut kfs: Vec<HighlightKeyframe>, min_gap_sec: f64) -> Vec<HighlightKeyframe> {
    kfs.sort_by(|a, b| a.timestamp_sec.total_cmp(&b.timestamp_sec));
    let mut out: Vec<HighlightKeyframe> = Vec::new();
    for kf in kfs {
        if out.last().map_or(true, |p| kf.timestamp_sec - p.timestamp_sec >= min_gap_sec) {
            out.push(kf);
        }
    }
    out
}

/// Parses Studio timeline projects: tracks[].clips[] each with its own `url`,
/// `fps` and `key_frame_track.node_list` (times in source frames, fov in radians).
fn parse_timeline_clips(project_path: &Path, min_gap_sec: f64) -> Result<Vec<ClipSource>> {
    let raw = fs::read_to_string(project_path)
        .with_context(|| format!("Failed to read project file {}", project_path.display()))?;
    let root: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid JSON in {}", project_path.display()))?;
    let project_fps = root.get("fps").and_then(Value::as_f64).unwrap_or(30.0);

    let mut sources: Vec<ClipSource> = Vec::new();
    let tracks = root.get("tracks").and_then(Value::as_array).cloned().unwrap_or_default();
    for track in &tracks {
        let clips = track.get("clips").and_then(Value::as_array).cloned().unwrap_or_default();
        for clip in &clips {
            let Some(url) = clip.get("url").and_then(Value::as_str) else { continue };
            let fps = clip
                .get("fps")
                .and_then(Value::as_f64)
                .filter(|f| *f > 0.0)
                .unwrap_or(project_fps);
            let nodes = clip
                .pointer("/key_frame_track/node_list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let kfs: Vec<HighlightKeyframe> = nodes
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|n| {
                    let frame = get_f64(n, &["src_time", "time"])?;
                    // Studio stores pan/tilt/roll/fov in radians.
                    let wrap = |deg: f64| (deg + 180.0).rem_euclid(360.0) - 180.0;
                    let rad = |keys: &[&str]| get_f64(n, keys).unwrap_or(0.0).to_degrees();
                    Some(HighlightKeyframe {
                        timestamp_sec: frame / fps,
                        yaw: wrap(rad(&["pan", "yaw"])),
                        pitch: wrap(rad(&["tilt", "pitch"])),
                        roll: wrap(rad(&["roll"])),
                        fov: get_f64(n, &["fov"]).map_or(90.0, f64::to_degrees),
                    })
                })
                .collect();

            let video = PathBuf::from(url);
            match sources.iter_mut().find(|s| s.video == video) {
                Some(existing) => existing.keyframes.extend(kfs),
                None => sources.push(ClipSource { video, keyframes: kfs }),
            }
        }
    }
    for s in &mut sources {
        s.keyframes = dedupe_keyframes(std::mem::take(&mut s.keyframes), min_gap_sec);
    }
    Ok(sources)
}

fn user_home() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn studio_app_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        if let Some(home) = user_home() {
            dirs.push(home.join("Library").join("Application Support").join("Insta360"));
        }
    } else if cfg!(target_os = "windows") {
        for var in ["LOCALAPPDATA", "APPDATA"] {
            if let Some(base) = env::var_os(var).map(PathBuf::from) {
                dirs.push(base.join("Insta360"));
            }
        }
    } else if let Some(home) = user_home() {
        dirs.push(home.join(".local").join("share").join("Insta360"));
        dirs.push(home.join(".config").join("Insta360"));
    }
    dirs
}

fn studio_search_roots() -> Vec<PathBuf> {
    let Some(home) = user_home() else {
        return Vec::new();
    };
    let studio = home.join("Documents").join("Insta360").join("Studio");
    vec![studio.join("TimelineProject"), studio.join("Project")]
}

fn is_studio_project(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("_backup.insproj") {
        return false;
    }
    lower.ends_with(".insprj") || lower.ends_with(".insproj")
}

fn project_display_name(path: &Path) -> String {
    let in_timeline = path.components().any(|c| c.as_os_str() == "TimelineProject");
    if in_timeline {
        if let Some(folder) = path.parent().and_then(|p| p.file_name()) {
            return folder.to_string_lossy().into_owned();
        }
    }

    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    loop {
        let lower = name.to_ascii_lowercase();
        let suffix = [".insprj", ".insproj", ".insv", ".mp4", ".lrv"]
            .into_iter()
            .find(|suffix| lower.ends_with(suffix));
        match suffix {
            Some(suffix) => name.truncate(name.len() - suffix.len()),
            None => break,
        }
    }
    name
}

fn list_recent_projects(limit: usize) -> Vec<StudioProject> {
    let mut projects = Vec::new();
    for root in studio_search_roots() {
        if !root.exists() {
            continue;
        }
        let walker = WalkDir::new(&root).into_iter().filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            name != "Cache" && name != "cscache" && !name.starts_with('.')
        });
        for entry in walker.filter_map(Result::ok) {
            let path = entry.path();
            if !is_studio_project(path) {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            projects.push(StudioProject {
                modified,
                name: project_display_name(path),
                path: path.to_path_buf(),
            });
        }
    }

    projects.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    projects.truncate(limit);
    projects
}

fn format_local_time(time: SystemTime) -> String {
    if time == SystemTime::UNIX_EPOCH {
        return "-".to_string();
    }
    let dt: DateTime<Local> = time.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

fn print_recent_projects() {
    let projects = list_recent_projects(10);
    if projects.is_empty() {
        println!("No Insta360 Studio projects found.");
        return;
    }
    eprintln!("Last {} Insta360 Studio projects:", projects.len());
    for (index, project) in projects.iter().enumerate() {
        println!(
            "{:02}\t{}\t{}\t{}",
            index + 1,
            format_local_time(project.modified),
            project.name.replace(['\t', '\n', '\r'], " "),
            project.path.display()
        );
    }
}

fn find_project_file(media_path: &Path) -> Option<PathBuf> {
    let home = user_home()?;
    let mut roots = vec![home.join("Documents").join("Insta360")];
    roots.extend(studio_app_data_dirs());
    if let Some(parent) = media_path.parent() {
        roots.push(parent.to_path_buf());
    }

    let target_name = media_path.file_name()?.to_string_lossy();
    let target_stem = media_path.file_stem()?.to_string_lossy();

    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(&root).into_iter().filter_map(Result::ok) {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext.eq_ignore_ascii_case("insprj") || ext.eq_ignore_ascii_case("insproj") {
                if let Ok(content) = fs::read_to_string(path) {
                    if content.contains(target_name.as_ref()) || content.contains(target_stem.as_ref()) {
                        let mtime = entry
                            .metadata()
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .unwrap_or(SystemTime::UNIX_EPOCH);
                        candidates.push((mtime, path.to_path_buf()));
                    }
                }
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn collect_media_refs(node: &Value, base: &Path, out: &mut Vec<PathBuf>) {
    match node {
        Value::String(s) => {
            let lower = s.to_ascii_lowercase();
            if lower.ends_with(".insv") || lower.ends_with(".mp4") {
                let p = PathBuf::from(s);
                if p.is_absolute() && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        Value::Array(arr) => arr.iter().for_each(|v| collect_media_refs(v, base, out)),
        Value::Object(map) => map.values().for_each(|v| collect_media_refs(v, base, out)),
        _ => {}
    }
}

/// Returns the first media file referenced by the project that exists on disk.
fn find_project_media(project_path: &Path) -> Result<PathBuf> {
    let raw = fs::read_to_string(project_path)
        .with_context(|| format!("Failed to read project file {}", project_path.display()))?;
    let root: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid JSON in {}", project_path.display()))?;
    let base = project_path.parent().unwrap_or(Path::new("."));
    let mut refs = Vec::new();
    collect_media_refs(&root, base, &mut refs);

    if let Some(found) = refs.iter().find(|p| p.is_file()) {
        return Ok(found.clone());
    }
    if refs.is_empty() {
        bail!("No video files referenced in {}", project_path.display());
    }
    let listed: Vec<String> = refs.iter().map(|p| format!("  {}", p.display())).collect();
    bail!(
        "None of the videos referenced by the project are available (is the card/drive mounted?):\n{}",
        listed.join("\n")
    )
}

fn get_f64(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<f64> {
    for &k in keys {
        if let Some(val) = map.get(k) {
            if let Some(num) = val.as_f64() {
                return Some(num);
            }
        }
    }
    None
}

fn extract_keyframes_recursive(node: &Value, results: &mut Vec<HighlightKeyframe>) {
    match node {
        Value::Object(map) => {
            for (k, v) in map {
                let kl = k.to_ascii_lowercase();
                let is_kf_array = matches!(
                    kl.as_str(),
                    "keyframes" | "camerakeyframes" | "markpoints" | "highlights"
                );

                if is_kf_array {
                    if let Some(arr) = v.as_array() {
                        for item in arr {
                            if let Some(obj) = item.as_object() {
                                let ts_keys = ["timestamp", "timems", "pts", "time", "position", "offset"];
                                let mut ts_sec = None;

                                for &tk in &ts_keys {
                                    if let Some(raw_val) = obj.get(tk).and_then(Value::as_f64) {
                                        let is_ms = matches!(tk, "timems" | "timestamp" | "pts")
                                            && raw_val > 100.0;
                                        ts_sec = Some(if is_ms { raw_val / 1000.0 } else { raw_val });
                                        break;
                                    }
                                }

                                if let Some(timestamp_sec) = ts_sec {
                                    results.push(HighlightKeyframe {
                                        timestamp_sec,
                                        yaw: get_f64(obj, &["yaw", "pan"]).unwrap_or(0.0),
                                        pitch: get_f64(obj, &["pitch", "tilt"]).unwrap_or(0.0),
                                        roll: get_f64(obj, &["roll"]).unwrap_or(0.0),
                                        fov: get_f64(obj, &["fov", "hfov"]).unwrap_or(90.0),
                                    });
                                }
                            }
                        }
                    }
                } else {
                    extract_keyframes_recursive(v, results);
                }
            }
        }
        Value::Array(arr) => {
            for elem in arr {
                extract_keyframes_recursive(elem, results);
            }
        }
        _ => {}
    }
}

fn parse_insprj(project_path: &Path, min_gap_sec: f64) -> Result<Vec<HighlightKeyframe>> {
    let raw = fs::read_to_string(project_path)
        .with_context(|| format!("Failed to read project file {}", project_path.display()))?;
    let root: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid JSON in {}", project_path.display()))?;

    let mut raw_kfs = Vec::new();
    extract_keyframes_recursive(&root, &mut raw_kfs);

    raw_kfs.sort_by(|a, b| a.timestamp_sec.total_cmp(&b.timestamp_sec));

    let mut deduped: Vec<HighlightKeyframe> = Vec::new();
    for kf in raw_kfs {
        let keep = match deduped.last() {
            Some(prev) => (kf.timestamp_sec - prev.timestamp_sec) >= min_gap_sec,
            None => true,
        };
        if keep {
            deduped.push(kf);
        }
    }
    Ok(deduped)
}

fn get_video_duration(video_path: &Path) -> Result<f64> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video_path)
        .output()
        .context("Failed to execute ffprobe (is ffmpeg installed via Homebrew?)")?;

    if !output.status.success() {
        bail!("ffprobe failed on {}", video_path.display());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .trim()
        .parse::<f64>()
        .context("Failed to parse duration from ffprobe output")
}

fn build_segments(
    keyframes: &[HighlightKeyframe],
    duration: f64,
    pre_sec: f64,
    post_sec: f64,
) -> Vec<Segment> {
    let mut intervals: Vec<Segment> = keyframes
        .iter()
        .filter_map(|kf| {
            let start = (kf.timestamp_sec - pre_sec).max(0.0);
            let end = (kf.timestamp_sec + post_sec).min(duration);
            if end > start {
                Some(Segment {
                    start,
                    end,
                    keyframe: kf.clone(),
                })
            } else {
                None
            }
        })
        .collect();

    if intervals.is_empty() {
        return intervals;
    }

    let mut merged = vec![intervals.remove(0)];
    for seg in intervals {
        let last = merged.last_mut().unwrap();
        if seg.start <= last.end {
            last.end = last.end.max(seg.end);
        } else {
            merged.push(seg);
        }
    }
    merged
}

fn new_uuid_v4() -> String {
    Uuid::new_v4().to_string()
}

/// Rewrites an Insta360 Studio `.insproj` timeline so only `[keyframe - pre, keyframe + post]`
/// segments remain, preserving all clip effects, stabilization, and keyframe camera angles.
fn cut_studio_project(
    project_path: &Path,
    dest_path: &Path,
    pre_sec: f64,
    post_sec: f64,
) -> Result<()> {
    let raw = fs::read_to_string(project_path)
        .with_context(|| format!("Failed to read project file {}", project_path.display()))?;
    let mut root: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid JSON in {}", project_path.display()))?;

    let project_fps = root.get("fps").and_then(Value::as_f64).filter(|f| *f > 0.0).unwrap_or(30.0);
    let tracks = root
        .get_mut("tracks")
        .and_then(Value::as_array_mut)
        .context("Project has no tracks[] array (only Studio timeline .insproj files are supported)")?;

    let mut total_segments = 0usize;
    let mut total_orig_clips = 0usize;
    let mut max_timeline_frames = 0u64;
    let mut summary_lines: Vec<String> = Vec::new();

    for track in tracks.iter_mut() {
        let Some(clips_val) = track.get_mut("clips") else { continue };
        let Some(orig_clips) = clips_val.as_array().cloned() else { continue };
        if orig_clips.is_empty() {
            continue;
        }
        total_orig_clips += orig_clips.len();

        let mut new_clips: Vec<Value> = Vec::new();
        let mut timeline_cursor: u64 = 0;

        for clip in &orig_clips {
            let Some(source_frames) = clip
                .get("sourceFrames")
                .or_else(|| clip.get("source_total_frames"))
                .and_then(Value::as_u64)
            else {
                continue;
            };
            let fps = clip
                .get("fps")
                .and_then(Value::as_f64)
                .filter(|f| *f > 0.0)
                .unwrap_or(project_fps);
            let left_trim = clip.get("leftTrim").and_then(Value::as_u64).unwrap_or(0);
            let right_trim = clip.get("rightTrim").and_then(Value::as_u64).unwrap_or(0);
            let active_end = source_frames.saturating_sub(right_trim);

            let mut frames: Vec<f64> = clip
                .pointer("/key_frame_track/node_list")
                .and_then(Value::as_array)
                .map(|nodes| {
                    nodes
                        .iter()
                        .filter_map(Value::as_object)
                        .filter_map(|n| get_f64(n, &["src_time", "time"]))
                        .filter(|&f| f >= left_trim as f64 && f <= active_end as f64)
                        .collect()
                })
                .unwrap_or_default();

            frames.sort_by(f64::total_cmp);
            let min_gap_frames = 0.5 * fps;
            let mut deduped: Vec<f64> = Vec::new();
            for f in frames {
                if deduped.last().map_or(true, |&prev| f - prev >= min_gap_frames) {
                    deduped.push(f);
                }
            }

            let pre_frames = (pre_sec * fps).round().max(0.0) as u64;
            let post_frames = (post_sec * fps).round().max(0.0) as u64;

            let mut segs: Vec<(u64, u64)> = Vec::new();
            for kf_frame in deduped {
                let kf = kf_frame.round() as u64;
                let s = kf.saturating_sub(pre_frames).max(left_trim);
                let e = (kf + post_frames).min(active_end);
                if e <= s {
                    continue;
                }
                if let Some(last) = segs.last_mut() {
                    if s <= last.1 {
                        last.1 = last.1.max(e);
                        continue;
                    }
                }
                segs.push((s, e));
            }

            let clip_name = clip.get("name").and_then(Value::as_str).unwrap_or("clip");
            let orig_src_id = clip
                .get("srcId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| clip.get("id").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();

            for (seg_start, seg_end) in segs {
                let mut new_clip = clip.clone();
                if let Some(obj) = new_clip.as_object_mut() {
                    obj.insert("id".into(), Value::String(new_uuid_v4()));
                    obj.insert("srcId".into(), Value::String(orig_src_id.clone()));
                    obj.insert("leftTrim".into(), Value::from(seg_start));
                    obj.insert("source_left_trim".into(), Value::from(seg_start));
                    let r_trim = source_frames.saturating_sub(seg_end);
                    obj.insert("rightTrim".into(), Value::from(r_trim));
                    obj.insert("source_right_trim".into(), Value::from(r_trim));
                    obj.insert("startFrame".into(), Value::from(timeline_cursor));
                }
                let seg_len = seg_end - seg_start;
                total_segments += 1;
                summary_lines.push(format!(
                    "  [{:02}] {} {:.2}s -> {:.2}s (timeline {:.2}s, {} frames)",
                    total_segments,
                    clip_name,
                    seg_start as f64 / fps,
                    seg_end as f64 / fps,
                    timeline_cursor as f64 / fps,
                    seg_len
                ));
                timeline_cursor += seg_len;
                new_clips.push(new_clip);
            }
        }

        max_timeline_frames = max_timeline_frames.max(timeline_cursor);
        *clips_val = Value::Array(new_clips);
    }

    if total_segments == 0 {
        bail!("No highlight keyframes found inside {}", project_path.display());
    }

    let formatted_mtime = Local::now().format("%Y.%m.%d %H:%M:%S").to_string();
    if let Some(obj) = root.as_object_mut() {
        obj.insert("frames".into(), Value::from(max_timeline_frames));
        obj.insert("markTrimIn".into(), Value::from(0));
        obj.insert("markTrimEnd".into(), Value::from(max_timeline_frames));
        obj.insert("markTrimVisible".into(), Value::from(false));
        obj.insert("lastModifiedTime".into(), Value::String(formatted_mtime.clone()));
    }

    if dest_path == project_path {
        let bak_path = PathBuf::from(format!("{}.bak", project_path.display()));
        if !bak_path.exists() {
            fs::copy(project_path, &bak_path)
                .with_context(|| format!("Failed to write backup {}", bak_path.display()))?;
            println!("Saved original backup -> {}", bak_path.display());
        }
    }

    let formatted = serde_json::to_string_pretty(&root)?;
    fs::write(dest_path, formatted)
        .with_context(|| format!("Failed to write updated project {}", dest_path.display()))?;

    if dest_path == project_path {
        if let Some(proj_id) = root.get("id").and_then(Value::as_str) {
            update_studio_project_index(proj_id, max_timeline_frames, &formatted_mtime)?;
        }
    }

    println!(
        "Updated Studio project ({} segments from {} clips, {:.2}s / {} frames) -> {}",
        total_segments,
        total_orig_clips,
        max_timeline_frames as f64 / project_fps,
        max_timeline_frames,
        dest_path.display()
    );
    for line in summary_lines {
        println!("{}", line);
    }
    Ok(())
}

/// Insta360 Studio caches each project's `frames` and `markTrimEnd` in
/// `nle/pro.insproj` under its app data directory. Updating it prevents Studio
/// from padding the exported video with black frames up to the old project duration.
fn update_studio_project_index(
    project_id: &str,
    frames: u64,
    last_modified: &str,
) -> Result<()> {
    for base in studio_app_data_dirs() {
        let index_path = base.join("Insta360 Studio").join("nle").join("pro.insproj");
        if !index_path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(&index_path)
            .with_context(|| format!("Failed to read {}", index_path.display()))?;
        let mut index: Value = serde_json::from_str(&raw)
            .with_context(|| format!("Invalid JSON in {}", index_path.display()))?;
        let Some(projects) = index.get_mut("projects").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut updated = false;
        for proj in projects {
            if proj.get("id").and_then(Value::as_str) == Some(project_id) {
                if let Some(obj) = proj.as_object_mut() {
                    obj.insert("frames".into(), Value::from(frames));
                    obj.insert("markTrimIn".into(), Value::from(0));
                    obj.insert("markTrimEnd".into(), Value::from(frames));
                    obj.insert("markTrimVisible".into(), Value::from(false));
                    obj.insert(
                        "lastModifiedTime".into(),
                        Value::String(last_modified.to_string()),
                    );
                    updated = true;
                }
            }
        }
        if updated {
            fs::write(&index_path, serde_json::to_string_pretty(&index)?)
                .with_context(|| format!("Failed to write {}", index_path.display()))?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod studio_app {
    use super::*;

    const STUDIO_BUNDLE_ID: &str = "com.insta360.studio";
    const STUDIO_PROCESS: &str = "studio-main";

    fn is_running() -> bool {
        Command::new("pgrep")
            .args(["-x", STUDIO_PROCESS])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_or(false, |s| s.success())
    }

    pub fn quit_if_running() -> Result<bool> {
        if !is_running() {
            return Ok(false);
        }
        println!("Closing Insta360 Studio...");
        let _ = Command::new("osascript")
            .args([
                "-e",
                &format!("tell application id \"{}\" to quit", STUDIO_BUNDLE_ID),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        for _ in 0..60 {
            if !is_running() {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        bail!("Insta360 Studio did not quit in time; please close it manually and retry.");
    }

    pub fn open() -> Result<()> {
        println!("Opening Insta360 Studio...");
        let status = Command::new("open")
            .args(["-b", STUDIO_BUNDLE_ID])
            .status()
            .context("Failed to launch Insta360 Studio")?;
        if !status.success() {
            bail!("Failed to launch Insta360 Studio (bundle {})", STUDIO_BUNDLE_ID);
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod studio_app {
    use super::*;

    const STUDIO_EXE: &str = "Insta360 Studio.exe";

    fn is_running() -> bool {
        Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {}", STUDIO_EXE), "/NH"])
            .output()
            .map_or(false, |o| {
                String::from_utf8_lossy(&o.stdout).contains(STUDIO_EXE)
            })
    }

    pub fn quit_if_running() -> Result<bool> {
        if !is_running() {
            return Ok(false);
        }
        println!("Closing Insta360 Studio...");
        let _ = Command::new("taskkill")
            .args(["/IM", STUDIO_EXE])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        for _ in 0..60 {
            if !is_running() {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        bail!("Insta360 Studio did not quit in time; please close it manually and retry.");
    }

    pub fn open() -> Result<()> {
        println!("Opening Insta360 Studio...");
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files\Insta360 Studio\Insta360 Studio.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Insta360 Studio\Insta360 Studio.exe"),
        ];
        if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(local.join("Programs").join("Insta360 Studio").join(STUDIO_EXE));
        }
        if let Some(exe) = candidates.into_iter().find(|p| p.is_file()) {
            Command::new(exe)
                .spawn()
                .context("Failed to launch Insta360 Studio")?;
            return Ok(());
        }
        let status = Command::new("cmd")
            .args(["/C", "start", "", "Insta360 Studio"])
            .status()
            .context("Failed to launch Insta360 Studio")?;
        if !status.success() {
            bail!("Could not find or launch Insta360 Studio");
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod studio_app {
    use super::*;

    pub fn quit_if_running() -> Result<bool> {
        Ok(false)
    }

    pub fn open() -> Result<()> {
        println!("Insta360 Studio auto-launch is only supported on macOS and Windows.");
        Ok(())
    }
}

fn quit_studio_if_running() -> Result<bool> {
    studio_app::quit_if_running()
}

fn open_studio() -> Result<()> {
    studio_app::open()
}

fn cut_and_stitch(
    sources: &[ClipSource],
    output_path: &Path,
    pre_sec: f64,
    post_sec: f64,
    reproject_360: bool,
    bitrate: &str,
) -> Result<()> {
    let total_kfs: usize = sources.iter().map(|s| s.keyframes.len()).sum();
    if total_kfs == 0 {
        bail!("No highlight keyframes found in the project");
    }

    let mut segments: Vec<(PathBuf, Segment)> = Vec::new();
    for src in sources.iter().filter(|s| !s.keyframes.is_empty()) {
        let duration = get_video_duration(&src.video)?;
        for seg in build_segments(&src.keyframes, duration, pre_sec, post_sec) {
            segments.push((src.video.clone(), seg));
        }
    }

    println!(
        "Found {} keyframes in {} video(s) -> {} highlight segments.",
        total_kfs,
        sources.iter().filter(|s| !s.keyframes.is_empty()).count(),
        segments.len()
    );

    let tmp_dir = TempDir::new().context("Failed to create temporary working directory")?;
    let mut part_paths = Vec::with_capacity(segments.len());

    for (idx, (video_path, seg)) in segments.iter().enumerate() {
        let kf = &seg.keyframe;
        println!(
            "  [{:02}] {} {:.3}s -> {:.3}s (center={:.3}s, yaw={:.1}, pitch={:.1}, fov={:.1})",
            idx + 1,
            video_path.file_name().unwrap_or_default().to_string_lossy(),
            seg.start,
            seg.end,
            kf.timestamp_sec,
            kf.yaw,
            kf.pitch,
            kf.fov
        );

        let part_path = tmp_dir.path().join(format!("part_{:04}.mp4", idx));
        let seg_len = seg.end - seg.start;

        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y",
            "-ss",
            &format!("{:.3}", seg.start),
            "-i",
        ])
        .arg(video_path)
        .args(["-t", &format!("{:.3}", seg_len)]);

        let is_insv = video_path
            .extension()
            .map_or(false, |e| e.eq_ignore_ascii_case("insv"));
        let h_fov = kf.fov.clamp(10.0, 160.0);
        let v_fov = 2.0 * ((h_fov.to_radians() / 2.0).tan() * 9.0 / 16.0).atan().to_degrees();
        let view = format!(
            "output=flat:yaw={:.2}:pitch={:.2}:roll={:.2}:h_fov={:.2}:v_fov={:.2}:w=1920:h=1080",
            kf.yaw, kf.pitch, kf.roll, h_fov, v_fov
        );
        if reproject_360 {
            if is_insv {
                bail!(
                    "--reproject-360 needs a stabilized 360° (equirectangular) MP4 exported from Studio; \
                     raw .insv lacks the gyro stabilization the keyframe angles are relative to."
                );
            }
            cmd.args(["-vf", &format!("v360=input=e:{view}")]);
        }

        let v_codec = if cfg!(target_os = "macos") {
            "h264_videotoolbox"
        } else {
            "libx264"
        };
        cmd.args([
            "-c:v",
            v_codec,
            "-b:v",
            bitrate,
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
        ])
        .arg(&part_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let status = cmd.status().context("Failed to spawn ffmpeg")?;
        if !status.success() {
            bail!("ffmpeg failed while encoding segment {}", idx + 1);
        }
        part_paths.push(part_path);
    }

    let concat_list_path = tmp_dir.path().join("concat.txt");
    let concat_body: String = part_paths
        .iter()
        .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
        .collect();
    fs::write(&concat_list_path, concat_body)?;

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let concat_status = Command::new("ffmpeg")
        .args(["-y", "-f", "concat", "-safe", "0", "-i"])
        .arg(&concat_list_path)
        .args(["-c", "copy"])
        .arg(output_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("Failed to run ffmpeg concat")?;

    if !concat_status.success() {
        bail!("ffmpeg concat failed when writing {}", output_path.display());
    }

    println!("Exported stitched highlight reel -> {}", output_path.display());
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();

    if args.list_projects {
        print_recent_projects();
        return Ok(());
    }

    let explicit_project = match &args.project {
        Some(p) => Some(
            fs::canonicalize(p)
                .with_context(|| format!("Project file not found: {}", p.display()))?,
        ),
        None => None,
    };

    let explicit_video = match &args.video {
        Some(v) => Some(
            fs::canonicalize(v).with_context(|| format!("Video file not found: {}", v.display()))?,
        ),
        None => None,
    };

    let project_path = match (explicit_project, &explicit_video) {
        (Some(p), _) => p,
        (None, Some(v)) => find_project_file(v).context(
            "Could not auto-locate matching .insprj/.insproj file. Pass it via --project",
        )?,
        (None, None) => bail!("Pass a video file or --project, or use --list-projects."),
    };
    println!("Using project file: {}", project_path.display());

    // Timeline projects: every clip carries its own video + keyframes.
    let mut sources = parse_timeline_clips(&project_path, 0.5)?;
    if let Some(v) = &explicit_video {
        let name = v.file_name();
        sources.retain(|s| s.video.file_name() == name);
        for s in &mut sources {
            s.video = v.clone();
        }
    }
    if sources.iter().all(|s| s.keyframes.is_empty()) {
        // Legacy/flat projects: generic keyframe scan against a single video.
        let video = match explicit_video {
            Some(v) => v,
            None => find_project_media(&project_path)?,
        };
        sources = vec![ClipSource { video, keyframes: parse_insprj(&project_path, 0.5)? }];
    }

    for s in &sources {
        println!("Using video file: {} ({} keyframes)", s.video.display(), s.keyframes.len());
    }

    if args.inspect {
        let mut i = 0;
        for s in &sources {
            let name = s.video.file_name().unwrap_or_default().to_string_lossy();
            for kf in &s.keyframes {
                i += 1;
                println!(
                    "{:02}. {} t={:.3}s | yaw={:.1} pitch={:.1} roll={:.1} fov={:.1}",
                    i, name, kf.timestamp_sec, kf.yaw, kf.pitch, kf.roll, kf.fov
                );
            }
        }
        return Ok(());
    }

    let out_is_insproj = args
        .output
        .as_ref()
        .and_then(|p| p.extension())
        .map_or(false, |e| e.eq_ignore_ascii_case("insproj"));

    if args.cut_project || out_is_insproj {
        let dest = args.output.unwrap_or_else(|| project_path.clone());
        let was_running = if dest == project_path {
            quit_studio_if_running()?
        } else {
            false
        };
        cut_studio_project(&project_path, &dest, args.pre, args.post)?;
        if was_running || args.open_studio {
            open_studio()?;
        }
        return Ok(());
    }

    let missing: Vec<String> = sources
        .iter()
        .filter(|s| !s.keyframes.is_empty() && !s.video.is_file())
        .map(|s| format!("  {}", s.video.display()))
        .collect();
    if !missing.is_empty() {
        bail!("Video files not available (is the card/drive mounted?):\n{}", missing.join("\n"));
    }

    let output_path = match args.output {
        Some(out) => out,
        None => {
            let first = &sources
                .iter()
                .find(|s| !s.keyframes.is_empty())
                .context("No highlight keyframes found in the project")?
                .video;
            let stem = first.file_stem().unwrap_or_default().to_string_lossy();
            first.with_file_name(format!("{}_highlights.mp4", stem))
        }
    };

    cut_and_stitch(
        &sources,
        &output_path,
        args.pre,
        args.post,
        args.reproject_360,
        &args.bitrate,
    )
}