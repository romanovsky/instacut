use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use tempfile::TempDir;

use crate::project::{ClipSource, HighlightKeyframe};

#[derive(Debug, Clone)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub keyframe: HighlightKeyframe,
}

pub fn get_video_duration(video_path: &Path) -> Result<f64> {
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
        .context("Failed to execute ffprobe (is ffmpeg installed?)")?;

    if !output.status.success() {
        bail!("ffprobe failed on {}", video_path.display());
    }

    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .context("Failed to parse duration from ffprobe output")
}

pub fn build_segments(
    keyframes: &[HighlightKeyframe],
    duration: f64,
    pre_sec: f64,
    post_sec: f64,
) -> Vec<Segment> {
    let intervals = keyframes.iter().filter_map(|kf| {
        let start = (kf.timestamp_sec - pre_sec).max(0.0);
        let end = (kf.timestamp_sec + post_sec).min(duration);
        (end > start).then(|| Segment {
            start,
            end,
            keyframe: kf.clone(),
        })
    });

    let mut merged: Vec<Segment> = Vec::new();
    for seg in intervals {
        if let Some(last) = merged.last_mut().filter(|l| seg.start <= l.end) {
            last.end = last.end.max(seg.end);
        } else {
            merged.push(seg);
        }
    }
    merged
}

pub fn cut_and_stitch(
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

    let mut segments: Vec<(&Path, Segment)> = Vec::new();
    let active_sources = sources.iter().filter(|s| !s.keyframes.is_empty());
    let mut source_count = 0usize;
    for src in active_sources {
        source_count += 1;
        let duration = get_video_duration(&src.video)?;
        for seg in build_segments(&src.keyframes, duration, pre_sec, post_sec) {
            segments.push((&src.video, seg));
        }
    }

    println!(
        "Found {total_kfs} keyframes in {source_count} video(s) -> {} highlight segments.",
        segments.len()
    );

    let tmp_dir = TempDir::new().context("Failed to create temporary working directory")?;
    let mut part_paths: Vec<PathBuf> = Vec::with_capacity(segments.len());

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

        let part_path = tmp_dir.path().join(format!("part_{idx:04}.mp4"));
        let seg_len = seg.end - seg.start;

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-ss", &format!("{:.3}", seg.start), "-i"])
            .arg(video_path)
            .args(["-t", &format!("{seg_len:.3}")]);

        if reproject_360 {
            let is_insv = video_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("insv"));
            if is_insv {
                bail!(
                    "--reproject-360 needs a stabilized 360° (equirectangular) MP4 exported from Studio; \
                     raw .insv lacks the gyro stabilization the keyframe angles are relative to."
                );
            }
            let h_fov = kf.fov.clamp(10.0, 160.0);
            let v_fov = 2.0
                * ((h_fov.to_radians() / 2.0).tan() * 9.0 / 16.0)
                    .atan()
                    .to_degrees();
            let vf = format!(
                "v360=input=e:output=flat:yaw={:.2}:pitch={:.2}:roll={:.2}:h_fov={:.2}:v_fov={:.2}:w=1920:h=1080",
                kf.yaw, kf.pitch, kf.roll, h_fov, v_fov
            );
            cmd.args(["-vf", &vf]);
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

    if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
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
        bail!(
            "ffmpeg concat failed when writing {}",
            output_path.display()
        );
    }

    println!(
        "Exported stitched highlight reel -> {}",
        output_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kf(t: f64) -> HighlightKeyframe {
        HighlightKeyframe {
            timestamp_sec: t,
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            fov: 90.0,
        }
    }

    #[test]
    fn merges_overlapping_and_clamps_bounds() {
        let segs = build_segments(&[kf(0.4), kf(1.8), kf(9.5)], 10.0, 1.0, 1.0);
        assert_eq!(segs.len(), 2);
        assert!((segs[0].start - 0.0).abs() < 1e-9);
        assert!((segs[0].end - 2.8).abs() < 1e-9);
        assert!((segs[1].start - 8.5).abs() < 1e-9);
        assert!((segs[1].end - 10.0).abs() < 1e-9);
    }
}
