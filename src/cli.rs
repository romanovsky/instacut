use std::path::PathBuf;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "instacut",
    version,
    about = "Cut Insta360 Studio timelines down to highlight keyframes."
)]
pub struct Args {
    /// Input .mp4 (exported from Studio) or .insv file (taken from --project if omitted)
    #[arg(required_unless_present_any = ["list_projects", "project"])]
    pub video: Option<PathBuf>,

    /// Path to .insprj or .insproj file (auto-detected if omitted)
    #[arg(short, long)]
    pub project: Option<PathBuf>,

    /// Output .mp4 path (or .insproj to write a separate project copy)
    #[arg(short, long)]
    pub output: Option<PathBuf>,

    /// Seconds before highlight
    #[arg(long, default_value_t = 1.0)]
    pub pre: f64,

    /// Seconds after highlight
    #[arg(long, default_value_t = 1.0)]
    pub post: f64,

    /// Apply ffmpeg v360 flat reprojection using keyframe camera angles
    #[arg(long, default_value_t = false)]
    pub reproject_360: bool,

    /// Target video bitrate
    #[arg(long, default_value = "45M")]
    pub bitrate: String,

    /// Only print parsed keyframes and exit
    #[arg(long, default_value_t = false)]
    pub inspect: bool,

    /// Update the .insproj timeline in-place with highlight cuts (for exporting in Insta360 Studio)
    #[arg(long, default_value_t = false)]
    pub cut_project: bool,

    /// Open Insta360 Studio after updating the project
    #[arg(long, default_value_t = false)]
    pub open_studio: bool,

    /// List the 10 most recently modified Insta360 Studio projects and exit
    #[arg(long, default_value_t = false)]
    pub list_projects: bool,
}
