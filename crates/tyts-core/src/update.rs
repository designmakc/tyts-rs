//! Only stable releases of Tyts RS, with the exact file our packaging scripts make.
use std::time::Duration;

use serde::Deserialize;

use crate::download::{DownloadError, Pinned, agent, request_error};

const LATEST: &str = "https://api.github.com/repos/designmakc/tyts-rs/releases/latest";
const DOWNLOAD: &str = "https://github.com/designmakc/tyts-rs/releases/download";
const WAIT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    pub file: Pinned,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    state: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn version(tag: &str) -> Option<[u32; 3]> {
    let tag = tag
        .strip_prefix("v.")
        .or_else(|| tag.strip_prefix('v'))
        .unwrap_or(tag);
    let number = |part: &str| {
        let n = part.parse::<u32>().ok()?;
        (n.to_string() == part).then_some(n)
    };
    let mut parts = tag.split('.');
    let major = number(parts.next()?)?;
    let minor = number(parts.next()?)?;
    let patch = number(parts.next().unwrap_or("0"))?;
    parts.next().is_none().then_some([major, minor, patch])
}

fn select(bytes: &[u8], current: &str, mac: bool) -> Result<Option<Update>, DownloadError> {
    let bad = DownloadError::NotWhole;
    let release: Release = serde_json::from_slice(bytes).map_err(|_| bad)?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let tag = release.tag_name;
    let next = version(&tag).ok_or(bad)?;
    if next <= version(current).ok_or(bad)? {
        return Ok(None);
    }
    let [major, minor, patch] = next;
    let version = format!("{major}.{minor}.{patch}");
    let suffix = if mac { "arm64.dmg" } else { "x64-setup.exe" };
    let name = format!("Tyts-RS-{version}-{suffix}");
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == name)
        .ok_or(bad)?;
    let url = format!("{DOWNLOAD}/{tag}/{name}");
    if asset.state != "uploaded"
        || asset.browser_download_url != url
        || !(1..=512 * 1024 * 1024).contains(&asset.size)
    {
        return Err(bad);
    }
    let digest = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(bad)?;
    Ok(Some(Update {
        version,
        file: Pinned {
            url,
            size: asset.size,
            sha256: digest.to_ascii_lowercase(),
        },
    }))
}

/// A repository with only pre-releases answers 404 until its first stable release.
pub fn check_update() -> Result<Option<Update>, DownloadError> {
    let response = agent(LATEST, WAIT)
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Tyts-RS")
        .config()
        .timeout_global(Some(WAIT))
        .max_redirects(0)
        .build()
        .call()
        .map_err(request_error);
    let mut response = match response {
        Err(DownloadError::Refused(404)) => return Ok(None),
        other => other?,
    };
    if response.status() != 200 {
        return Err(DownloadError::Refused(response.status().as_u16()));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(request_error)?;
    select(&bytes, env!("CARGO_PKG_VERSION"), cfg!(target_os = "macos"))
}

#[cfg(test)]
mod tests;
