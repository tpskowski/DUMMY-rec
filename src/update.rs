//! Only the compiled-in GitHub repository can supply releases. Local cache
//! entries are for display only. Download always re-fetches release metadata.
mod http;
pub(crate) mod install;
#[cfg(test)]
mod tests;
mod ui;

use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::atomic::AtomicUsize,
    time::{SystemTime, UNIX_EPOCH},
};
pub use ui::Updates;

const REPO: &str = "https://github.com/tpskowski/DUMMY-rec";
const API: &str = "https://api.github.com/repos/tpskowski/DUMMY-rec/releases/latest";
const EXE: &str = "DUMMY-rec.exe";
const SETUP: &str = "DUMMY-rec-Setup.exe";
const SETUP_SUM: &str = "DUMMY-rec-Setup.exe.sha256";
const SUM: &str = "DUMMY-rec.exe.sha256";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_EXE: usize = 128 * 1024 * 1024;
const MAX_JSON: usize = 1024 * 1024;
const CANCELLED: usize = usize::MAX;
const STAGING: usize = 101;
const DAY: u64 = 86_400;
type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Asset {
    id: u64,
    name: String,
    browser_download_url: String,
    size: usize,
    state: String,
    digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Release {
    id: u64,
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

impl Release {
    fn asset(&self, name: &str, limit: usize) -> Result<&Asset> {
        let mut matches = self
            .assets
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(name));
        let a = matches
            .next()
            .ok_or_else(|| format!("GitHub release is missing {name}."))?;
        if a.id == 0
            || matches.next().is_some()
            || a.name != name
            || a.state != "uploaded"
            || !(1..=limit).contains(&a.size)
            || a.browser_download_url
                != format!("{REPO}/releases/download/{}/{name}", self.tag_name)
        {
            return Err(format!("Invalid GitHub release asset: {name}."));
        }
        Ok(a)
    }

    fn available(&self, installed: &str, skip: Option<&str>) -> Result<bool> {
        if self.draft || self.prerelease || skip == Some(&self.tag_name) {
            return Ok(false);
        }
        let v = parse_tag(&self.tag_name)?;
        let current = Version::parse(installed).map_err(|_| "Invalid installed version.")?;
        if !v.pre.is_empty() || !v.cmp_precedence(&current).is_gt() {
            return Ok(false);
        }
        if self.id == 0 || self.html_url != format!("{REPO}/releases/tag/{}", self.tag_name) {
            return Err("Unexpected GitHub repository or release.".into());
        }
        self.asset(EXE, MAX_EXE)?;
        self.asset(SUM, 1024)?;
        Ok(true)
    }
}

fn parse_tag(tag: &str) -> Result<Version> {
    let v = tag
        .strip_prefix('v')
        .and_then(|s| Version::parse(s).ok())
        .ok_or("Invalid GitHub release tag.")?;
    if !v.build.is_empty()
        || [v.major, v.minor, v.patch]
            .iter()
            .any(|&n| n > u16::MAX as u64)
    {
        return Err("Unsupported release version.".into());
    }
    Ok(v)
}

fn latest() -> Result<Option<Release>> {
    let Some(json) = http::get(API, MAX_JSON, None)? else {
        return Ok(None);
    };
    decode(&json).map(Some)
}

fn decode(json: &[u8]) -> Result<Release> {
    let release: Release =
        serde_json::from_slice(json).map_err(|_| "GitHub returned invalid release data.")?;
    Ok(release)
}

#[derive(Serialize, Deserialize)]
struct Cache {
    checked: u64,
    release: Option<Release>,
}

fn check(
    folder: &Path,
    manual: bool,
    skip: Option<&str>,
    now: u64,
    fetch: impl FnOnce() -> Result<Option<Release>>,
) -> Result<Option<Release>> {
    let path = folder.join("update-cache.json");
    // Serialize the timestamp reservation across simultaneous app launches.
    // Fail closed for automatic requests if the timestamp cannot be persisted.
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join("update-cache.lock"))
        .and_then(|f| {
            f.try_lock().map_err(std::io::Error::from)?;
            Ok(f)
        });
    if lock.is_err() && !manual {
        return Ok(None);
    }
    let old = File::open(&path)
        .ok()
        .and_then(|f| serde_json::from_reader::<_, Cache>(f.take((MAX_JSON * 2) as u64)).ok());
    let recent = old
        .as_ref()
        .is_some_and(|c| c.checked <= now && now - c.checked < DAY);
    let release = if recent && !manual {
        old.and_then(|c| c.release)
    } else {
        let mut cache = Cache {
            checked: now,
            release: old.and_then(|c| c.release),
        };
        if lock.is_ok() && crate::project::atomic_json(&path, &cache).is_err() && !manual {
            return Ok(None);
        }
        cache.release = fetch()?;
        if lock.is_ok() {
            let _ = crate::project::atomic_json(&path, &cache);
        }
        cache.release
    };
    if let Some(r) = release
        && r.available(CURRENT, skip)?
    {
        return Ok(Some(r));
    }
    Ok(None)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn sha256(data: &[u8]) -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut hash = [0u8; 32];
    let len = data.len().try_into().map_err(|_| "File too large.")?;
    // SAFETY: the input slice and output array remain valid for this synchronous call.
    if unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            len,
            hash.as_mut_ptr(),
            32,
        )
    } != 0
    {
        return Err("Windows could not calculate SHA-256.".into());
    }
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

fn checksum(data: &[u8], name: &str) -> Result<String> {
    let text = std::str::from_utf8(data).map_err(|_| "Invalid checksum encoding.")?;
    let hash = text
        .trim_end_matches(['\r', '\n'])
        .strip_suffix(name)
        .and_then(|s| s.strip_suffix("  "))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Invalid checksum file for the selected download.")?;
    Ok(hash.to_ascii_lowercase())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Package {
    Portable,
    Installer,
}

impl Package {
    fn assets(self) -> (&'static str, &'static str) {
        match self {
            Self::Portable => (EXE, SUM),
            Self::Installer => (SETUP, SETUP_SUM),
        }
    }
}

fn download(
    shown: &Release,
    progress: &AtomicUsize,
    package: Package,
) -> Result<install::Prepared> {
    let (data, sum) = obtain(shown, progress, package, latest()?, http::get)?;
    if progress.swap(STAGING, std::sync::atomic::Ordering::Relaxed) == CANCELLED {
        return Err("Cancelled.".into());
    }
    install::stage(&data, &sum, &shown.tag_name, package)
}

fn obtain(
    shown: &Release,
    progress: &AtomicUsize,
    package: Package,
    current: Option<Release>,
    get: impl Fn(&str, usize, Option<&AtomicUsize>) -> Result<Option<Vec<u8>>>,
) -> Result<(Vec<u8>, String)> {
    let (name, sum_name) = package.assets();
    let current = current.ok_or("The selected release is no longer available.")?;
    if current.id != shown.id
        || current.tag_name != shown.tag_name
        || !current.available(CURRENT, None)?
        || current.asset(name, MAX_EXE)? != shown.asset(name, MAX_EXE)?
        || current.asset(sum_name, 1024)? != shown.asset(sum_name, 1024)?
    {
        return Err("The latest release changed. Check for updates again.".into());
    }
    let fetch = |asset: &Asset, progress: Option<&AtomicUsize>| -> Result<Vec<u8>> {
        let data = get(&asset.browser_download_url, asset.size, progress)?
            .ok_or("Release asset no longer available.")?;
        if data.len() != asset.size {
            return Err("Incomplete download. Try again.".into());
        }
        if let Some(digest) = &asset.digest
            && digest != &format!("sha256:{}", sha256(&data)?)
        {
            return Err("The download does not match GitHub’s asset digest.".into());
        }
        Ok(data)
    };
    let sum = checksum(&fetch(current.asset(sum_name, 1024)?, None)?, name)?;
    let exe = current.asset(name, MAX_EXE)?;
    let data = fetch(exe, Some(progress))?;
    if sha256(&data)? != sum {
        return Err("SHA-256 mismatch. The download was discarded.".into());
    }
    Ok((data, sum))
}
