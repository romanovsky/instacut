# instacut

instacut turns Insta360 Studio highlights into one MP4. You mark highlights and set camera angles in Insta360 Studio (X4 / X5). instacut reads those marks and angles, cuts a short clip around each highlight (1 second before and 1 second after by default), and stitches the clips into a single `.mp4`.

It has a command-line interface and a small macOS app.

## Workflow

1. In Insta360 Studio, open footage from an X4 or X5, mark highlights, and set the camera angle for each mark. Studio stores this in a project file (`.insprj` or `.insproj`).
2. Export the video from Studio as `.mp4`, or point instacut at the original `.insv`.
3. Run instacut. It finds the matching project, reads highlight timestamps and angles (yaw, pitch, roll, field of view), cuts each window, and concatenates the pieces.

Overlapping windows are merged. Highlights closer than 0.5 seconds are treated as one mark. The default output path is `<video>_highlights.mp4` next to the input.

If you omit `--project`, instacut searches for a project whose contents mention the video file name:

- `~/Documents/Insta360`
- `~/Library/Application Support/Insta360`
- the directory that contains the video

When several projects match, the most recently modified one is used.

## CLI

```bash
instacut video.mp4
instacut video.mp4 --project ~/Documents/Insta360/clip.insprj
instacut video.insv --pre 1 --post 1 --output highlights.mp4
instacut video.mp4 --inspect
instacut video.mp4 --reproject-360
instacut --list-projects
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `video` | required | Input `.mp4` (exported from Studio) or `.insv` |
| `-p`, `--project` | auto-detect | Path to the `.insprj` or `.insproj` file |
| `-o`, `--output` | `<video>_highlights.mp4` | Output `.mp4` |
| `--pre` | `1.0` | Seconds to keep before each highlight |
| `--post` | `1.0` | Seconds to keep after each highlight |
| `--reproject-360` | off | Reproject each clip to a flat view with ffmpeg `v360`, using the keyframe yaw, pitch, roll, and field of view (1920×1080) |
| `--bitrate` | `45M` | Video bitrate for the `h264_videotoolbox` encoder |
| `--inspect` | off | Print parsed keyframes and exit without cutting |
| `--list-projects` | off | Print the 10 most recently modified Studio projects and exit. No video argument. Each line is `index`, local modified time, name, and path, separated by tabs |

Each segment is encoded with VideoToolbox (`h264_videotoolbox`) and AAC audio, then copied together with ffmpeg’s concat demuxer.

## macOS app

`Instacut.app` is a SwiftUI window around the same CLI. On launch it lists the 10 most recently modified Studio projects (timeline projects by folder name, and per-clip `.insprj` files). Choose one to use it as the project file. Choose a video, optionally override the project file, set the before/after lengths, and toggle v360 reprojection. Choosing a video lists the detected highlights. **Export Stitched MP4** writes the output file and reveals it in Finder.

## Dependencies

Runtime:

- **ffmpeg** (includes `ffprobe`), on `PATH`. The app looks in `/opt/homebrew/bin` and `/usr/local/bin`. Install with Homebrew:

  ```bash
  brew install ffmpeg
  ```

  Export uses the `h264_videotoolbox` encoder. `--reproject-360` also needs ffmpeg’s `v360` filter. Both are in the Homebrew ffmpeg build on macOS.

Build (macOS 13 or later):

- **Rust** and Cargo, to build the `instacut` CLI
- **Swift** (`swiftc`), from the Xcode Command Line Tools, to build the app UI

  ```bash
  xcode-select --install
  ```

Rust crates (pulled in by Cargo): `clap`, `serde_json`, `anyhow`, `walkdir`, `tempfile`.

## Build

```bash
./build.sh
open Instacut.app
```

`build.sh` compiles the release CLI, compiles `InstacutApp.swift`, and packs both binaries into `Instacut.app`. To build only the CLI:

```bash
cargo build --release
./target/release/instacut --help
```
