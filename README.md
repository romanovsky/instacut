# instacut

instacut turns Insta360 Studio highlight keyframes into a tight highlight reel. You mark highlights and set camera angles in Insta360 Studio (X4 / X5), and instacut either:

1. **Cuts the Studio project in-place (`--cut-project`)** — trims the `.insproj` timeline down to `[keyframe - pre, keyframe + post]` windows (preserving Studio's FlowState stabilization, lens stitching, and reframed camera angles), then reopens Studio so you can export the final video directly.
2. **Cuts and stitches with ffmpeg** — extracts highlight windows from an exported `.mp4` (optionally with `--reproject-360` for 360° MP4s) and stitches them using `h264_videotoolbox`.

It has a command-line interface and a macOS SwiftUI app (`Instacut.app`).

## Recommended Workflow (Cut Studio Project)

1. In Insta360 Studio, create a timeline project, mark keyframes at your highlight moments, and frame the camera angle for each mark.
2. Run `instacut --cut-project --open-studio --project <path/to/project.insproj>` (or pick the project in `Instacut.app` and click **Cut Studio Project**).
3. instacut:
   - Gracefully closes Insta360 Studio if it's running so any recent edits are flushed to disk.
   - Saves a one-time `.insproj.bak` backup of the original timeline.
   - Splits and trims each clip around its keyframes (`--pre` / `--post`, merging overlaps) across multi-clip timelines.
   - Updates `frames`, `markTrimEnd`, and `lastModifiedTime` in both the `.insproj` and Studio's `nle/pro.insproj` index so the exported duration matches the cut timeline.
   - Reopens Insta360 Studio with the updated project at the top of the **Project** tab.
4. Open the project in Studio and export.

## CLI

```bash
# List the 10 most recent Insta360 Studio projects
instacut --list-projects

# Inspect keyframes detected in a project (video is resolved from the project)
instacut --inspect --project ~/Documents/Insta360/Studio/TimelineProject/MyTrip/<id>.insproj

# Cut a Studio timeline project in-place and reopen Studio
instacut --cut-project --open-studio --project ~/Documents/Insta360/Studio/TimelineProject/MyTrip/<id>.insproj

# Cut and stitch an exported MP4 directly with ffmpeg
instacut video.mp4 --pre 1 --post 1 --output highlights.mp4
instacut video.mp4 --reproject-360
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `video` | from `--project` | Input `.mp4` or `.insv` (optional when `--project` is passed) |
| `-p`, `--project` | auto-detect | Path to `.insprj` or `.insproj` file |
| `-o`, `--output` | `<video>_highlights.mp4` | Output `.mp4` (or `.insproj` to write a separate project copy) |
| `--pre` | `1.0` | Seconds to keep before each highlight |
| `--post` | `1.0` | Seconds to keep after each highlight |
| `--cut-project` | off | Rewrite the `.insproj` timeline in-place with highlight cuts |
| `--open-studio` | off | Launch Insta360 Studio after cutting |
| `--reproject-360` | off | Reproject 360° equirectangular `.mp4` clips to 1920×1080 flat view using keyframe angles |
| `--bitrate` | `45M` | Video bitrate for `h264_videotoolbox` |
| `--inspect` | off | Print parsed keyframes and exit |
| `--list-projects` | off | Print the 10 most recently modified Studio projects and exit |

## macOS App

`Instacut.app` wraps the CLI in a SwiftUI window:

- Lists your 10 most recently modified Studio projects on launch.
- Selecting a project automatically resolves its video(s) and lists detected keyframes.
- Adjust **Before** / **After** durations, then click **Cut Studio Project** (updates the `.insproj` and reopens Insta360 Studio) or **Export Stitched MP4** (renders directly via ffmpeg).

## Dependencies

Runtime:
- **ffmpeg** / **ffprobe** (needed for MP4 cutting/stitching; `brew install ffmpeg`).

Build (macOS 13+):
- **Rust** & Cargo (`cargo`)
- **Swift** (`swiftc`) via Xcode Command Line Tools (`xcode-select --install`)

## Build

```bash
./build.sh
open Instacut.app
```
