use anyhow::Result;

#[cfg(target_os = "macos")]
mod platform {
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::Duration;

    use anyhow::{bail, Context, Result};

    const STUDIO_BUNDLE_ID: &str = "com.insta360.studio";
    const STUDIO_PROCESS: &str = "studio-main";

    fn is_running() -> bool {
        Command::new("pgrep")
            .args(["-x", STUDIO_PROCESS])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn quit_if_running() -> Result<bool> {
        if !is_running() {
            return Ok(false);
        }
        println!("Closing Insta360 Studio...");
        let _ = Command::new("osascript")
            .args([
                "-e",
                &format!("tell application id \"{STUDIO_BUNDLE_ID}\" to quit"),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        for _ in 0..60 {
            if !is_running() {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(150));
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
            bail!("Failed to launch Insta360 Studio (bundle {STUDIO_BUNDLE_ID})");
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::env;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::Duration;

    use anyhow::{bail, Context, Result};

    const STUDIO_EXE: &str = "Insta360 Studio.exe";

    fn is_running() -> bool {
        Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {STUDIO_EXE}"), "/NH"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(STUDIO_EXE))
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
            thread::sleep(Duration::from_millis(150));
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
            candidates.push(
                local
                    .join("Programs")
                    .join("Insta360 Studio")
                    .join(STUDIO_EXE),
            );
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
mod platform {
    use anyhow::Result;

    pub fn quit_if_running() -> Result<bool> {
        Ok(false)
    }

    pub fn open() -> Result<()> {
        println!("Insta360 Studio auto-launch is only supported on macOS and Windows.");
        Ok(())
    }
}

pub fn quit_if_running() -> Result<bool> {
    platform::quit_if_running()
}

pub fn open() -> Result<()> {
    platform::open()
}
