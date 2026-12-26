use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_API_URL: &str = "https://api.github.com/repos/cutbypham/timerust/releases/latest";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub enum UpdateStatus {
    UpToDate {
        latest: String,
    },
    Available {
        version: String,
        html_url: String,
        installer_url: Option<String>,
    },
    Error(String),
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

pub fn check_latest_release() -> UpdateStatus {
    let user_agent = format!("TimeRust/{CURRENT_VERSION}");
    let output = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            &format!("User-Agent: {user_agent}"),
            "-H",
            "Accept: application/vnd.github+json",
            LATEST_API_URL,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let output = match output {
        Ok(o) => o,
        Err(e) => return UpdateStatus::Error(format!("Failed to run curl.exe: {e}")),
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.trim();
        return UpdateStatus::Error(if msg.is_empty() {
            "Could not reach GitHub Releases.".to_owned()
        } else {
            format!("Update check failed: {msg}")
        });
    }

    let release: GitHubRelease = match serde_json::from_slice(&output.stdout) {
        Ok(r) => r,
        Err(e) => return UpdateStatus::Error(format!("Invalid release JSON: {e}")),
    };

    let remote = release.tag_name.trim().trim_start_matches('v').to_owned();
    if is_newer(&remote, CURRENT_VERSION) {
        let installer_url = release
            .assets
            .into_iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.starts_with("timerust-setup-") && n.ends_with(".exe")
            })
            .map(|a| a.browser_download_url);

        UpdateStatus::Available {
            version: remote,
            html_url: release.html_url,
            installer_url,
        }
    } else {
        UpdateStatus::UpToDate { latest: remote }
    }
}

pub fn download_installer(url: &str, version: &str) -> Result<PathBuf, String> {
    let dest = std::env::temp_dir().join(format!("TimeRust-Setup-v{version}.exe"));
    let output = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to run curl.exe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Download failed: {}", stderr.trim()));
    }
    Ok(dest)
}

fn is_newer(remote: &str, local: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };

    let r = parse(remote);
    let l = parse(local);
    let len = r.len().max(l.len());
    for i in 0..len {
        let rv = *r.get(i).unwrap_or(&0);
        let lv = *l.get(i).unwrap_or(&0);
        if rv != lv {
            return rv > lv;
        }
    }
    false
}
