//! Auto-updater: check GitHub releases via the server proxy, download the
//! platform asset, and hand off to a helper script that swaps binaries once
//! this process exits (Windows locks running executables).

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    #[serde(default)]
    #[allow(dead_code)] // informational; UI shows tag/url not sizes yet
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateInfo {
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

/// Parse the /api/v1/update/latest response.
pub fn parse_check(v: &serde_json::Value) -> Option<UpdateInfo> {
    serde_json::from_value(v.clone()).ok()
}

/// Compare "v1.2.3"-style tags against the running CARGO_PKG_VERSION.
pub fn is_newer(tag: &str, current: &str) -> bool {
    fn parts(s: &str) -> Vec<u64> {
        s.trim_start_matches('v')
            .split(['.', '-'])
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    }
    let (a, b) = (parts(tag), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (*a.get(i).unwrap_or(&0), *b.get(i).unwrap_or(&0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Pick the downloadable asset for this platform.
pub fn pick_asset<'a>(info: &'a UpdateInfo) -> Option<&'a Asset> {
    let needle = if cfg!(windows) {
        "windows-x64.zip"
    } else {
        "linux-x64.tar.gz"
    };
    info.assets
        .iter()
        .find(|a| a.name.contains(needle))
        .or_else(|| info.assets.first())
}

/// Download an asset to `dest` (blocking; call from a worker thread).
pub fn download(url: &str, dest: &Path) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let mut resp = client.get(url).send()?;
    if !resp.status().is_success() {
        anyhow::bail!("download failed: HTTP {}", resp.status());
    }
    let mut f = std::fs::File::create(dest)?;
    std::io::copy(&mut resp, &mut f)?;
    Ok(())
}

/// Write the platform-specific apply script and return its path.
/// The script waits for this process to exit, swaps binaries next to the
/// running exe, restarts pdm-daemon, and relaunches pdm-ui.
pub fn write_apply_script(
    pkg: &Path,      // downloaded zip/tarball
    work_dir: &Path, // temp extraction dir
    exe_dir: &Path,  // directory containing the running binaries
    ui_pid: u32,
) -> Result<PathBuf> {
    std::fs::create_dir_all(work_dir)?;
    let script = if cfg!(windows) {
        work_dir.join("pdm-apply-update.ps1")
    } else {
        work_dir.join("pdm-apply-update.sh")
    };
    let pkg_s = pkg.display().to_string().replace('\\', "\\\\");
    let dir_s = exe_dir.display().to_string().replace('\\', "\\\\");
    let work_s = work_dir.display().to_string().replace('\\', "\\\\");
    let body = if cfg!(windows) {
        format!(
            r#"$ErrorActionPreference = 'SilentlyContinue'
$targetPid = {ui_pid}
while (Get-Process -Id $targetPid) {{ Start-Sleep -Milliseconds 300 }}
Expand-Archive -LiteralPath '{pkg_s}' -DestinationPath '{work_s}\extracted' -Force
Get-ChildItem '{work_s}\extracted' -Filter *.exe | Copy-Item -Destination '{dir_s}' -Force
Start-Process -FilePath '{dir_s}\pdm-daemon.exe' -WindowStyle Hidden
Start-Process -FilePath '{dir_s}\pdm-ui.exe'
"#
        )
    } else {
        format!(
            r#"#!/bin/sh
# wait for pdm-ui to exit, then swap binaries and relaunch
while kill -0 {ui_pid} 2>/dev/null; do sleep 0.3; done
mkdir -p '{work_s}/extracted'
tar xzf '{pkg_s}' -C '{work_s}/extracted'
cp '{work_s}/extracted'/pdm-* '{dir_s}/' 2>/dev/null
pkill -f 'pdm-daemon' 2>/dev/null
nohup '{dir_s}/pdm-daemon' >/dev/null 2>&1 &
nohup '{dir_s}/pdm-ui' >/dev/null 2>&1 &
"#
        )
    };
    std::fs::write(&script, body)?;
    Ok(script)
}

/// Spawn the apply script detached (no console window on Windows).
pub fn spawn_apply(script: &Path) -> Result<()> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg(script);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.spawn().context("spawn apply script")?;
    Ok(())
}
