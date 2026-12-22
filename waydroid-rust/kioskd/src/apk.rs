//! Kiosk Satellite download, installation and launch.

use crate::android::{self, User};
use crate::config::{self, Options, PACKAGE, STATE_DIR};
use crate::proc;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::fs;

const RELEASE_API: &str = "https://api.github.com/repos/jxlarrea/kiosk-satellite/releases/latest";
const INSTALLED: &str = "installed_version";

#[derive(Debug, PartialEq)]
pub struct Release {
    version: String,
    url: String,
    sha256: Option<String>,
}

pub fn installed() -> Result<bool> {
    let out = android::sh(User::Shell, &format!("pm list packages {PACKAGE}"), proc::secs(20))?;
    Ok(out.lines().any(|l| l.trim() == format!("package:{PACKAGE}")))
}

fn pick(release: &Value, arch: &str) -> Option<Release> {
    let abi = if arch == "aarch64" { "arm64-v8a" } else { "x86_64" };
    let assets = release["assets"].as_array()?;
    let name = |a: &Value| a["name"].as_str().unwrap_or("").to_string();
    let universal =
        |n: &str| n.ends_with(".apk") && !["arm64", "armeabi", "x86"].iter().any(|abi| n.contains(abi));
    let asset = assets
        .iter()
        .find(|a| name(a).ends_with(".apk") && name(a).contains(abi))
        .or_else(|| assets.iter().find(|a| universal(&name(a))))?;
    Some(Release {
        version: release["tag_name"].as_str()?.to_string(),
        url: asset["browser_download_url"].as_str()?.to_string(),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(String::from),
    })
}

fn latest(o: &Options) -> Result<Release> {
    let url = o.apk_url.trim();
    if !url.is_empty() {
        return Ok(Release { version: format!("custom {url}"), url: url.into(), sha256: None });
    }
    let text = proc::run(
        &["curl", "-fsSL", "--retry", "3", "--retry-all-errors", "-m", "30", "-A", "kioskd", RELEASE_API],
        proc::secs(120),
    )?;
    pick(&serde_json::from_str(&text)?, std::env::consts::ARCH).context("no suitable APK in the latest release")
}

fn download(r: &Release) -> Result<String> {
    let path = format!("{STATE_DIR}/kiosk-satellite.apk");
    let verify = |p: &str| -> Result<bool> {
        let Some(want) = &r.sha256 else { return Ok(true) };
        let got = proc::run(&["sha256sum", p], proc::secs(120))?;
        Ok(got.split_whitespace().next() == Some(want.as_str()))
    };
    if r.sha256.is_some() && fs::exists(&path)? && verify(&path)? {
        return Ok(path);
    }
    info!("Downloading Kiosk Satellite {}", r.version);
    let part = format!("{path}.part");
    let _ = fs::remove_file(&part);
    proc::run(
        &[
            "curl", "-fsSL", "--retry", "5", "--retry-all-errors", "--connect-timeout", "20",
            "--speed-limit", "1000", "--speed-time", "60", "-o", &part, &r.url,
        ],
        proc::secs(3600),
    )?;
    if !verify(&part)? {
        let _ = fs::remove_file(&part);
        bail!("the downloaded APK is corrupt (checksum mismatch)");
    }
    fs::rename(&part, &path)?;
    Ok(path)
}

fn install(apk: &str, o: &Options) -> Result<()> {
    // Same file seen from both sides of the container boundary.
    let host = "/root/.local/share/waydroid/data/local/tmp/kiosk-satellite.apk";
    let android = "/data/local/tmp/kiosk-satellite.apk";
    fs::copy(apk, host).context("staging APK")?;
    proc::run(&["chmod", "644", host], proc::secs(5))?;
    // -r keeps app data and settings.
    let result = android::sh(User::Shell, &format!("pm install -r -d {android}"), proc::secs(600));
    let _ = fs::remove_file(host);
    let out = result?;
    if !out.contains("Success") {
        bail!("pm install: {out}");
    }
    grant_permissions(o);
    Ok(())
}

fn grant_permissions(o: &Options) {
    let mut runtime = vec![
        "RECORD_AUDIO", "POST_NOTIFICATIONS", "ACCESS_FINE_LOCATION", "ACCESS_COARSE_LOCATION",
        "BLUETOOTH_SCAN", "BLUETOOTH_CONNECT", "READ_EXTERNAL_STORAGE", "WRITE_EXTERNAL_STORAGE",
    ];
    if o.enable_camera {
        runtime.push("CAMERA");
    }
    // Permissions the installed version does not declare are rejected; fine.
    let mut script: String =
        runtime.iter().map(|p| format!("pm grant {PACKAGE} android.permission.{p} 2>/dev/null\n")).collect();
    for op in ["SYSTEM_ALERT_WINDOW", "WRITE_SETTINGS", "RECORD_AUDIO"] {
        script += &format!("appops set {PACKAGE} {op} allow\n");
    }
    script += &format!("dumpsys deviceidle whitelist +{PACKAGE} >/dev/null");
    android::try_sh(User::Shell, "app permissions", &script, proc::secs(60));
}

/// Install or update if needed. Returns true if the app was (re)installed.
pub fn update(o: &Options, present: bool) -> Result<bool> {
    if present && !o.auto_update_apk {
        return Ok(false);
    }
    let release = latest(o)?;
    if present && config::stamp_matches(INSTALLED, &release.version) {
        info!("Kiosk Satellite {} is up to date", release.version);
        return Ok(false);
    }
    let apk = download(&release)?;
    info!("Installing Kiosk Satellite {}", release.version);
    install(&apk, o)?;
    config::write_stamp(INSTALLED, &release.version);
    info!("Kiosk Satellite {} installed", release.version);
    Ok(true)
}

/// Compile the app ahead of time so later launches skip the interpreter/JIT.
/// Once per version, in the background.
pub fn optimize() {
    let version = fs::read_to_string(format!("{STATE_DIR}/{INSTALLED}")).unwrap_or_default();
    if version.is_empty() || config::stamp_matches("optimized_version", &version) {
        return;
    }
    let cmd = format!("cmd package compile -m speed -f {PACKAGE}");
    match android::sh(User::Shell, &cmd, proc::secs(900)) {
        Ok(out) if out.contains("Success") => {
            config::write_stamp("optimized_version", &version);
            info!("Kiosk Satellite compiled for faster starts");
        }
        Ok(out) => warn!("app optimization: {out}"),
        Err(e) => warn!("app optimization: {e:#}"),
    }
}

pub fn launch() -> Result<()> {
    let out = android::sh(User::Shell, &format!("am start -n {PACKAGE}/.MainActivity 2>&1"), proc::secs(30))?;
    if out.contains("Error") {
        bail!("{out}");
    }
    Ok(())
}

/// None when Android did not answer, so that a busy system is not mistaken
/// for a crashed app.
pub fn running() -> Option<bool> {
    let o = android::exec(User::Root, &format!("pidof {PACKAGE}; echo ."), proc::secs(10)).ok()?;
    o.stdout.ends_with('.').then(|| o.stdout != ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Value {
        let a = |n: &str| serde_json::json!({"name": n, "browser_download_url": format!("https://x/{n}"), "digest": "sha256:ab"});
        serde_json::json!({"tag_name": "1.2", "assets": [
            a("k-1.2.apk"), a("k-1.2.arm64-v8a.apk"), a("k-1.2.armeabi-v7a.apk")]})
    }

    #[test]
    fn picks_matching_abi() {
        let r = pick(&release(), "aarch64").unwrap();
        assert_eq!((r.url.as_str(), r.sha256.as_deref()), ("https://x/k-1.2.arm64-v8a.apk", Some("ab")));
    }

    #[test]
    fn falls_back_to_universal_only() {
        assert_eq!(pick(&release(), "x86_64").unwrap().url, "https://x/k-1.2.apk");
    }
}
