use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local};
use serde_json::{Map, Value};
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct StudioProject {
    pub modified: SystemTime,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct HighlightKeyframe {
    pub timestamp_sec: f64,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub fov: f64,
}

/// One source video together with the keyframes that belong to it.
#[derive(Debug, Clone)]
pub struct ClipSource {
    pub video: PathBuf,
    pub keyframes: Vec<HighlightKeyframe>,
}

pub fn user_home() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn studio_app_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        if let Some(home) = user_home() {
            dirs.push(
                home.join("Library")
                    .join("Application Support")
                    .join("Insta360"),
            );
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
    !lower.ends_with("_backup.insproj")
        && (lower.ends_with(".insprj") || lower.ends_with(".insproj"))
}

fn project_display_name(path: &Path) -> String {
    if path
        .components()
        .any(|c| c.as_os_str() == "TimelineProject")
    {
        if let Some(folder) = path.parent().and_then(|p| p.file_name()) {
            return folder.to_string_lossy().into_owned();
        }
    }

    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    while let Some(suffix) = [".insprj", ".insproj", ".insv", ".mp4", ".lrv"]
        .into_iter()
        .find(|suffix| name.to_ascii_lowercase().ends_with(suffix))
    {
        name.truncate(name.len() - suffix.len());
    }
    name
}

pub fn list_recent_projects(limit: usize) -> Vec<StudioProject> {
    let mut projects = Vec::new();
    for root in studio_search_roots().into_iter().filter(|r| r.exists()) {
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

    projects.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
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

pub fn print_recent_projects() {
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

pub fn find_project_file(media_path: &Path) -> Option<PathBuf> {
    let home = user_home()?;
    let mut roots = vec![home.join("Documents").join("Insta360")];
    roots.extend(studio_app_data_dirs());
    if let Some(parent) = media_path.parent() {
        roots.push(parent.to_path_buf());
    }

    let target_name = media_path.file_name()?.to_string_lossy();
    let target_stem = media_path.file_stem()?.to_string_lossy();

    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    for root in roots.into_iter().filter(|r| r.exists()) {
        for entry in WalkDir::new(&root).into_iter().filter_map(Result::ok) {
            let path = entry.path();
            let is_proj = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                e.eq_ignore_ascii_case("insprj") || e.eq_ignore_ascii_case("insproj")
            });
            if !is_proj {
                continue;
            }
            if let Ok(content) = fs::read_to_string(path) {
                if content.contains(target_name.as_ref()) || content.contains(target_stem.as_ref())
                {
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

    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn collect_media_refs(node: &Value, out: &mut Vec<PathBuf>) {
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
        Value::Array(arr) => arr.iter().for_each(|v| collect_media_refs(v, out)),
        Value::Object(map) => map.values().for_each(|v| collect_media_refs(v, out)),
        _ => {}
    }
}

/// Returns the first media file referenced by the project that exists on disk.
pub fn find_project_media(project_path: &Path) -> Result<PathBuf> {
    let root = read_project_json(project_path)?;
    let mut refs = Vec::new();
    collect_media_refs(&root, &mut refs);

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

fn read_project_json(project_path: &Path) -> Result<Value> {
    let raw = fs::read_to_string(project_path)
        .with_context(|| format!("Failed to read project file {}", project_path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("Invalid JSON in {}", project_path.display()))
}

fn get_f64(map: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|&k| map.get(k).and_then(Value::as_f64))
}

fn dedupe_keyframes(mut kfs: Vec<HighlightKeyframe>, min_gap_sec: f64) -> Vec<HighlightKeyframe> {
    kfs.sort_by(|a, b| a.timestamp_sec.total_cmp(&b.timestamp_sec));
    let mut out: Vec<HighlightKeyframe> = Vec::new();
    for kf in kfs {
        if out
            .last()
            .is_none_or(|p| kf.timestamp_sec - p.timestamp_sec >= min_gap_sec)
        {
            out.push(kf);
        }
    }
    out
}

/// Parses Studio timeline projects: `tracks[].clips[]` each with its own `url`,
/// `fps` and `key_frame_track.node_list` (times in source frames, fov in radians).
pub fn parse_timeline_clips(project_path: &Path, min_gap_sec: f64) -> Result<Vec<ClipSource>> {
    let root = read_project_json(project_path)?;
    let project_fps = root.get("fps").and_then(Value::as_f64).unwrap_or(30.0);

    let mut sources: Vec<ClipSource> = Vec::new();
    let Some(tracks) = root.get("tracks").and_then(Value::as_array) else {
        return Ok(sources);
    };

    for track in tracks {
        let Some(clips) = track.get("clips").and_then(Value::as_array) else {
            continue;
        };
        for clip in clips {
            let Some(url) = clip.get("url").and_then(Value::as_str) else {
                continue;
            };
            let fps = clip
                .get("fps")
                .and_then(Value::as_f64)
                .filter(|f| *f > 0.0)
                .unwrap_or(project_fps);
            let kfs: Vec<HighlightKeyframe> = clip
                .pointer("/key_frame_track/node_list")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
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
            if let Some(existing) = sources.iter_mut().find(|s| s.video == video) {
                existing.keyframes.extend(kfs);
            } else {
                sources.push(ClipSource {
                    video,
                    keyframes: kfs,
                });
            }
        }
    }

    for s in &mut sources {
        s.keyframes = dedupe_keyframes(std::mem::take(&mut s.keyframes), min_gap_sec);
    }
    Ok(sources)
}

fn extract_keyframes_recursive(node: &Value, results: &mut Vec<HighlightKeyframe>) {
    match node {
        Value::Object(map) => {
            for (k, v) in map {
                let is_kf_array = matches!(
                    k.to_ascii_lowercase().as_str(),
                    "keyframes" | "camerakeyframes" | "markpoints" | "highlights"
                );
                if is_kf_array {
                    for obj in v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_object)
                    {
                        let ts_keys = ["timestamp", "timems", "pts", "time", "position", "offset"];
                        let ts_sec = ts_keys.iter().find_map(|&tk| {
                            let raw_val = obj.get(tk).and_then(Value::as_f64)?;
                            let is_ms =
                                matches!(tk, "timems" | "timestamp" | "pts") && raw_val > 100.0;
                            Some(if is_ms { raw_val / 1000.0 } else { raw_val })
                        });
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
                } else {
                    extract_keyframes_recursive(v, results);
                }
            }
        }
        Value::Array(arr) => arr
            .iter()
            .for_each(|elem| extract_keyframes_recursive(elem, results)),
        _ => {}
    }
}

pub fn parse_insprj(project_path: &Path, min_gap_sec: f64) -> Result<Vec<HighlightKeyframe>> {
    let root = read_project_json(project_path)?;
    let mut raw_kfs = Vec::new();
    extract_keyframes_recursive(&root, &mut raw_kfs);
    Ok(dedupe_keyframes(raw_kfs, min_gap_sec))
}

/// Rewrites an Insta360 Studio `.insproj` timeline so only `[keyframe - pre, keyframe + post]`
/// segments remain, preserving all clip effects, stabilization, and keyframe camera angles.
pub fn cut_studio_project(
    project_path: &Path,
    dest_path: &Path,
    pre_sec: f64,
    post_sec: f64,
) -> Result<()> {
    let mut root = read_project_json(project_path)?;
    let project_fps = root
        .get("fps")
        .and_then(Value::as_f64)
        .filter(|f| *f > 0.0)
        .unwrap_or(30.0);
    let tracks = root
        .get_mut("tracks")
        .and_then(Value::as_array_mut)
        .context(
            "Project has no tracks[] array (only Studio timeline .insproj files are supported)",
        )?;

    let mut total_segments = 0usize;
    let mut total_orig_clips = 0usize;
    let mut max_timeline_frames = 0u64;
    let mut summary_lines: Vec<String> = Vec::new();

    for track in tracks.iter_mut() {
        let Some(clips_val) = track.get_mut("clips") else {
            continue;
        };
        let Some(orig_clips) = clips_val.as_array() else {
            continue;
        };
        if orig_clips.is_empty() {
            continue;
        }
        total_orig_clips += orig_clips.len();

        let mut new_clips: Vec<Value> = Vec::new();
        let mut timeline_cursor: u64 = 0;

        for clip in orig_clips {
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
                .into_iter()
                .flatten()
                .filter_map(Value::as_object)
                .filter_map(|n| get_f64(n, &["src_time", "time"]))
                .filter(|&f| f >= left_trim as f64 && f <= active_end as f64)
                .collect();

            frames.sort_by(f64::total_cmp);
            let min_gap_frames = 0.5 * fps;
            let mut deduped: Vec<f64> = Vec::new();
            for f in frames {
                if deduped
                    .last()
                    .is_none_or(|&prev| f - prev >= min_gap_frames)
                {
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
                if let Some(last) = segs.last_mut().filter(|l| s <= l.1) {
                    last.1 = last.1.max(e);
                } else {
                    segs.push((s, e));
                }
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
                    let r_trim = source_frames.saturating_sub(seg_end);
                    obj.insert("id".into(), Value::String(Uuid::new_v4().to_string()));
                    obj.insert("srcId".into(), Value::String(orig_src_id.clone()));
                    obj.insert("leftTrim".into(), Value::from(seg_start));
                    obj.insert("source_left_trim".into(), Value::from(seg_start));
                    obj.insert("rightTrim".into(), Value::from(r_trim));
                    obj.insert("source_right_trim".into(), Value::from(r_trim));
                    obj.insert("startFrame".into(), Value::from(timeline_cursor));
                }
                let seg_len = seg_end - seg_start;
                total_segments += 1;
                summary_lines.push(format!(
                    "  [{total_segments:02}] {clip_name} {:.2}s -> {:.2}s (timeline {:.2}s, {seg_len} frames)",
                    seg_start as f64 / fps,
                    seg_end as f64 / fps,
                    timeline_cursor as f64 / fps,
                ));
                timeline_cursor += seg_len;
                new_clips.push(new_clip);
            }
        }

        max_timeline_frames = max_timeline_frames.max(timeline_cursor);
        *clips_val = Value::Array(new_clips);
    }

    if total_segments == 0 {
        bail!(
            "No highlight keyframes found inside {}",
            project_path.display()
        );
    }

    let formatted_mtime = Local::now().format("%Y.%m.%d %H:%M:%S").to_string();
    if let Some(obj) = root.as_object_mut() {
        obj.insert("frames".into(), Value::from(max_timeline_frames));
        obj.insert("markTrimIn".into(), Value::from(0));
        obj.insert("markTrimEnd".into(), Value::from(max_timeline_frames));
        obj.insert("markTrimVisible".into(), Value::from(false));
        obj.insert(
            "lastModifiedTime".into(),
            Value::String(formatted_mtime.clone()),
        );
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
        "Updated Studio project ({total_segments} segments from {total_orig_clips} clips, {:.2}s / {max_timeline_frames} frames) -> {}",
        max_timeline_frames as f64 / project_fps,
        dest_path.display()
    );
    for line in summary_lines {
        println!("{line}");
    }
    Ok(())
}

/// Insta360 Studio caches each project's `frames` and `markTrimEnd` in
/// `nle/pro.insproj` under its app data directory. Updating it prevents Studio
/// from padding the exported video with black frames up to the old project duration.
fn update_studio_project_index(project_id: &str, frames: u64, last_modified: &str) -> Result<()> {
    for base in studio_app_data_dirs() {
        let index_path = base.join("Insta360 Studio").join("nle").join("pro.insproj");
        if !index_path.is_file() {
            continue;
        }
        let mut index = read_project_json(&index_path)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn studio_project_filter_ignores_backups() {
        assert!(is_studio_project(Path::new("/a/b/foo.insproj")));
        assert!(is_studio_project(Path::new("/a/b/foo.INSPRJ")));
        assert!(!is_studio_project(Path::new("/a/b/foo_backup.insproj")));
        assert!(!is_studio_project(Path::new("/a/b/foo.insproj.bak")));
    }

    #[test]
    fn display_name_handles_timeline_and_flat_projects() {
        assert_eq!(
            project_display_name(Path::new("/x/TimelineProject/Kirkwood/abc.insproj")),
            "Kirkwood"
        );
        assert_eq!(
            project_display_name(Path::new("/x/Project/VID_001.insv.insprj")),
            "VID_001"
        );
    }

    #[test]
    fn cut_studio_project_merges_and_updates_frames() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("proj.insproj");
        let dst = dir.path().join("out.insproj");

        let sample = json!({
            "id": "p1",
            "fps": 60,
            "frames": 2000,
            "tracks": [{
                "type": 0,
                "clips": [
                    {
                        "id": "c1",
                        "name": "VID_001.insv",
                        "url": "/tmp/VID_001.insv",
                        "fps": 60,
                        "sourceFrames": 1000,
                        "leftTrim": 0,
                        "rightTrim": 0,
                        "startFrame": 0,
                        "key_frame_track": {
                            "node_list": [
                                {"src_time": 120, "pan": 0.5, "tilt": 0.0, "fov": 1.2},
                                {"src_time": 180, "pan": 0.6, "tilt": 0.0, "fov": 1.2}
                            ]
                        }
                    },
                    {
                        "id": "c2",
                        "name": "VID_002.insv",
                        "url": "/tmp/VID_002.insv",
                        "fps": 60,
                        "sourceFrames": 1000,
                        "leftTrim": 0,
                        "rightTrim": 0,
                        "startFrame": 1000,
                        "key_frame_track": {"node_list": []}
                    }
                ]
            }]
        });
        fs::write(&src, serde_json::to_string_pretty(&sample).unwrap()).unwrap();

        cut_studio_project(&src, &dst, 1.0, 1.0).unwrap();

        let out: Value = serde_json::from_str(&fs::read_to_string(&dst).unwrap()).unwrap();
        assert_eq!(out["frames"], 180);
        assert_eq!(out["markTrimEnd"], 180);
        let clips = out["tracks"][0]["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0]["leftTrim"], 60);
        assert_eq!(clips[0]["rightTrim"], 760);
        assert_eq!(clips[0]["startFrame"], 0);
        assert_eq!(clips[0]["srcId"], "c1");
        assert_ne!(clips[0]["id"], "c1");
    }
}
