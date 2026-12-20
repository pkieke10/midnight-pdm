//! Auto-updater: check GitHub releases via the server proxy, download the
//! platform asset, and hand off to a helper script that swaps binaries once
//! this process exits (Windows locks running executables).

use anyhow::{Context, Result};
use serde::Deserialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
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

/// Parse the `/api/v1/update/latest` response.
pub fn parse_check(v: &serde_json::Value) -> Option<UpdateInfo> {
    serde_json::from_value(v.clone()).ok()
}

/// Split `v1.2.3-rc.1+build` into numeric core parts and optional prerelease.
fn parse_version(s: &str) -> (Vec<u64>, Option<&str>) {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split('+').next().unwrap_or(s);
    match s.split_once('-') {
        Some((core, pre)) => (parse_core(core), Some(pre)),
        None => (parse_core(s), None),
    }
}

fn parse_core(core: &str) -> Vec<u64> {
    core.split('.')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect()
}

/// Semver-style prerelease ordering: numeric identifiers compare numerically
/// and sort before alphanumeric ones.
fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(nx), Ok(ny)) => nx.cmp(&ny),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Compare a `"v1.2.3"`-style release tag against the running version.
/// A release is newer than its prereleases (`1.2.3 > 1.2.3-rc1`), and
/// malformed/non-numeric versions never look newer.
pub fn is_newer(tag: &str, current: &str) -> bool {
    let (a_core, a_pre) = parse_version(tag);
    let (b_core, b_pre) = parse_version(current);
    if a_core.is_empty() || b_core.is_empty() {
        return false;
    }
    for i in 0..a_core.len().max(b_core.len()) {
        let x = a_core.get(i).copied().unwrap_or(0);
        let y = b_core.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    match (a_pre, b_pre) {
        (None, None) => false,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => cmp_prerelease(a, b) == Ordering::Greater,
    }
}

/// Pick the downloadable asset for this platform. Falls back to the sole
/// asset only when the release has exactly one (custom packaging); with
/// several assets, an unknown naming scheme must not install the wrong OS.
pub fn pick_asset(info: &UpdateInfo) -> Option<&Asset> {
    let needle = if cfg!(windows) {
        "windows-x64.zip"
    } else {
        "linux-x64.tar.gz"
    };
    info.assets
        .iter()
        .find(|a| a.name.contains(needle))
        .or_else(|| {
            if info.assets.len() == 1 {
                info.assets.first()
            } else {
                None
            }
        })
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

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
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
    let extract = work_dir.join("extracted");
    let body = if cfg!(windows) {
        windows_apply_script(pkg, &extract, exe_dir, ui_pid)
    } else {
        let pkg = sh_quote(&pkg.display().to_string());
        let work = sh_quote(&extract.display().to_string());
        let dir = sh_quote(&exe_dir.display().to_string());
        let daemon = sh_quote(&exe_dir.join("pdm-daemon").display().to_string());
        let ui = sh_quote(&exe_dir.join("pdm-ui").display().to_string());
        format!(
            r#"#!/bin/sh
set -eu
# wait for pdm-ui to exit, then stop the daemon before replacing binaries
while kill -0 {ui_pid} 2>/dev/null; do sleep 0.3; done
pkill -x pdm-daemon 2>/dev/null || true
while pgrep -x pdm-daemon >/dev/null 2>&1; do sleep 0.3; done
mkdir -p {work}
tar xzf {pkg} -C {work}
for name in pdm-ui pdm-daemon pdm-cli pdm-server; do
    test -f {work}/$name
done
cp {work}/pdm-* {dir}/
nohup {daemon} >/dev/null 2>&1 &
nohup {ui} >/dev/null 2>&1 &
"#
        )
    };
    std::fs::write(&script, body)?;
    Ok(script)
}

/*
 * Windows updater is kept as an explicit helper so it can be checked on
 * non-Windows development hosts too.
 */
#[allow(dead_code)]
fn windows_apply_script(pkg: &Path, work: &Path, dir: &Path, ui_pid: u32) -> String {
    let daemon = ps_quote(&dir.join("pdm-daemon.exe").display().to_string());
    let ui = ps_quote(&dir.join("pdm-ui.exe").display().to_string());
    let log = ps_quote(
        &work
            .parent()
            .unwrap_or(work)
            .join("update.log")
            .display()
            .to_string(),
    );
    let pkg = ps_quote(&pkg.display().to_string());
    let work = ps_quote(&work.display().to_string());
    let dir = ps_quote(&dir.display().to_string());
    format!(
        r#"$ErrorActionPreference = 'Stop'
$targetPid = {ui_pid}
try {{
    while (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{ Start-Sleep -Milliseconds 300 }}
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Process -Name 'pdm-daemon' -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {{ Start-Sleep -Milliseconds 300 }}
    if (Get-Process -Name 'pdm-daemon' -ErrorAction SilentlyContinue) {{ throw 'pdm-daemon did not stop; binaries were not replaced' }}
    Expand-Archive -LiteralPath {pkg} -DestinationPath {work} -Force
    foreach ($name in @('pdm-ui.exe', 'pdm-daemon.exe', 'pdm-cli.exe', 'pdm-server.exe')) {{
        $source = Join-Path {work} $name
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {{ throw "update package is missing $name" }}
    }}
    Get-ChildItem -LiteralPath {work} -Filter *.exe -File | Copy-Item -Destination {dir} -Force -ErrorAction Stop
    Start-Process -FilePath {daemon} -WindowStyle Hidden
    Start-Process -FilePath {ui}
}} catch {{
    $_ | Out-String | Set-Content -LiteralPath {log} -Encoding UTF8
    if (Test-Path -LiteralPath {ui}) {{ Start-Process -FilePath {ui} }}
}}
"#
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.into(),
            url: format!("https://example.invalid/{name}"),
        }
    }

    #[test]
    fn parse_check_reads_release_payload() {
        let v = serde_json::json!({
            "tag": "v0.3.3",
            "url": "https://github.com/x/y/releases/tag/v0.3.3",
            "assets": [
                {"name": "midnight-pdm-linux-x64.tar.gz", "browser_download_url": "https://example.invalid/linux"},
                {"name": "midnight-pdm-windows-x64.zip", "browser_download_url": "https://example.invalid/win"}
            ]
        });
        let info = parse_check(&v).unwrap();
        assert_eq!(info.tag, "v0.3.3");
        assert_eq!(info.assets.len(), 2);
        assert!(parse_check(&serde_json::json!("nope")).is_none());
        let empty = parse_check(&serde_json::json!({})).unwrap();
        assert!(empty.tag.is_empty());
        assert!(empty.assets.is_empty());
    }

    #[test]
    fn newer_versions_compare_numerically() {
        assert!(is_newer("v1.2.3", "1.2.2"));
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("1.2.3", "1.2.2"));
        assert!(is_newer("v1.2.4", "1.2.3"));
        assert!(!is_newer("1.2.3", "1.2.3"));
        assert!(!is_newer("v1.2.3", "v1.2.4"));
        assert!(!is_newer("1.9.9", "1.10.0"));
        assert!(!is_newer("garbage", "1.2.3"));
        assert!(!is_newer("1.2.3", "garbage"));
    }

    #[test]
    fn prerelease_ordering_follows_semver() {
        assert!(!is_newer("v1.2.3-rc1", "1.2.3"));
        assert!(is_newer("v1.2.3", "1.2.3-rc1"));
        assert!(is_newer("v1.2.3-rc2", "1.2.3-rc1"));
        assert!(is_newer("v1.2.3-rc.10", "1.2.3-rc.2"));
        assert!(is_newer("v1.2.3-rc.1", "1.2.3-beta.9"));
        assert!(!is_newer("v1.2.3-beta.9", "1.2.3-rc.1"));
        assert!(!is_newer("v1.2.3-rc.1", "1.2.3-rc.1"));
        assert_eq!(cmp_prerelease("rc.1", "rc.1"), Ordering::Equal);
        assert_eq!(cmp_prerelease("1", "alpha"), Ordering::Less);
    }

    #[test]
    fn pick_asset_matches_platform_and_handles_unknown_layouts() {
        let info = UpdateInfo {
            tag: "v1".into(),
            url: "https://example.invalid".into(),
            assets: vec![
                asset("midnight-pdm-linux-x64.tar.gz"),
                asset("midnight-pdm-windows-x64.zip"),
            ],
        };
        let picked = pick_asset(&info).unwrap();
        if cfg!(windows) {
            assert!(picked.name.contains("windows-x64.zip"));
        } else {
            assert!(picked.name.contains("linux-x64.tar.gz"));
        }

        let ambiguous = UpdateInfo {
            assets: vec![asset("thing-a.tar.gz"), asset("thing-b.zip")],
            ..info.clone()
        };
        assert!(pick_asset(&ambiguous).is_none());

        let single = UpdateInfo {
            assets: vec![asset("custom-name.pkg")],
            ..info
        };
        assert_eq!(pick_asset(&single).unwrap().name, "custom-name.pkg");

        let none = UpdateInfo {
            assets: vec![],
            tag: String::new(),
            url: String::new(),
        };
        assert!(pick_asset(&none).is_none());
    }

    #[test]
    fn apply_script_writes_quoted_platform_script() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg's.zip");
        let work = tmp.path().join("work space");
        let exe_dir = tmp.path().join("bin dir");
        let script = write_apply_script(&pkg, &work, &exe_dir, 1234).unwrap();
        assert!(script.exists());
        let body = std::fs::read_to_string(&script).unwrap();
        assert!(body.contains("1234"));
        assert!(body.contains(&work.join("extracted").display().to_string()));
        if cfg!(windows) {
            assert!(script.ends_with("pdm-apply-update.ps1"));
            assert!(body.contains("Expand-Archive"));
            // Single quotes in paths are doubled for PowerShell literals.
            assert!(body.contains("pkg''s.zip"));
        } else {
            assert!(script.ends_with("pdm-apply-update.sh"));
            assert!(body.contains("tar xzf"));
            // Single quotes in paths use the POSIX '\'' escape.
            assert!(body.contains("pkg'\\''s.zip"));
            assert!(body.contains("pdm-daemon'"));
        }
    }

    #[test]
    fn windows_apply_script_stops_daemon_and_checks_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let body = windows_apply_script(
            &tmp.path().join("update.zip"),
            &tmp.path().join("extracted"),
            &tmp.path().join("bin"),
            4321,
        );
        assert!(body.contains("Get-Process -Name 'pdm-daemon'"));
        assert!(body.contains("Copy-Item -Destination"));
        assert!(body.contains("-ErrorAction Stop"));
        assert!(body.contains("pdm-daemon did not stop"));
        assert!(body.contains("update.log"));
        assert!(!body.contains("SilentlyContinue'\nExpand-Archive"));
    }

    #[test]
    fn quoting_helpers_escape_quotes() {
        assert_eq!(sh_quote("a'b"), "'a'\\''b'");
        assert_eq!(ps_quote("a'b"), "'a''b'");
        assert_eq!(sh_quote("/tmp/plain"), "'/tmp/plain'");
    }
}
