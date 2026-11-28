mod cli;
mod project;
mod studio;
mod video;

use std::fs;

use anyhow::{bail, Context, Result};
use clap::Parser;

use crate::cli::Args;
use crate::project::ClipSource;

fn main() -> Result<()> {
    let args = Args::parse();

    if args.list_projects {
        project::print_recent_projects();
        return Ok(());
    }

    let explicit_project = args
        .project
        .as_ref()
        .map(|p| {
            fs::canonicalize(p).with_context(|| format!("Project file not found: {}", p.display()))
        })
        .transpose()?;

    let explicit_video = args
        .video
        .as_ref()
        .map(|v| {
            fs::canonicalize(v).with_context(|| format!("Video file not found: {}", v.display()))
        })
        .transpose()?;

    let project_path = match (explicit_project, &explicit_video) {
        (Some(p), _) => p,
        (None, Some(v)) => project::find_project_file(v).context(
            "Could not auto-locate matching .insprj/.insproj file. Pass it via --project",
        )?,
        (None, None) => bail!("Pass a video file or --project, or use --list-projects."),
    };
    println!("Using project file: {}", project_path.display());

    let mut sources = project::parse_timeline_clips(&project_path, 0.5)?;
    if let Some(v) = &explicit_video {
        let name = v.file_name();
        sources.retain(|s| s.video.file_name() == name);
        for s in &mut sources {
            s.video = v.clone();
        }
    }
    if sources.iter().all(|s| s.keyframes.is_empty()) {
        let video = match explicit_video {
            Some(v) => v,
            None => project::find_project_media(&project_path)?,
        };
        sources = vec![ClipSource {
            video,
            keyframes: project::parse_insprj(&project_path, 0.5)?,
        }];
    }

    for s in &sources {
        println!(
            "Using video file: {} ({} keyframes)",
            s.video.display(),
            s.keyframes.len()
        );
    }

    if args.inspect {
        let mut idx = 0usize;
        for s in &sources {
            let name = s.video.file_name().unwrap_or_default().to_string_lossy();
            for kf in &s.keyframes {
                idx += 1;
                println!(
                    "{idx:02}. {name} t={:.3}s | yaw={:.1} pitch={:.1} roll={:.1} fov={:.1}",
                    kf.timestamp_sec, kf.yaw, kf.pitch, kf.roll, kf.fov
                );
            }
        }
        return Ok(());
    }

    let out_is_insproj = args
        .output
        .as_ref()
        .and_then(|p| p.extension())
        .is_some_and(|e| e.eq_ignore_ascii_case("insproj"));

    if args.cut_project || out_is_insproj {
        let dest = args.output.unwrap_or_else(|| project_path.clone());
        let was_running = if dest == project_path {
            studio::quit_if_running()?
        } else {
            false
        };
        project::cut_studio_project(&project_path, &dest, args.pre, args.post)?;
        if was_running || args.open_studio {
            studio::open()?;
        }
        return Ok(());
    }

    let missing: Vec<String> = sources
        .iter()
        .filter(|s| !s.keyframes.is_empty() && !s.video.is_file())
        .map(|s| format!("  {}", s.video.display()))
        .collect();
    if !missing.is_empty() {
        bail!(
            "Video files not available (is the card/drive mounted?):\n{}",
            missing.join("\n")
        );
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
            first.with_file_name(format!("{stem}_highlights.mp4"))
        }
    };

    video::cut_and_stitch(
        &sources,
        &output_path,
        args.pre,
        args.post,
        args.reproject_360,
        &args.bitrate,
    )
}
