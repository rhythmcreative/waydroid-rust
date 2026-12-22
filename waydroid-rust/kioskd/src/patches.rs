//! Compatibility overlay for running Android inside a nested container.
//!
//! Building it means loop-mounting both images and rewriting ~100 files, which
//! took ~26 s on every boot. It only depends on the images and on this code,
//! so it is cached until either changes.

use crate::{config, proc};
use anyhow::{Context, Result};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// Bump whenever the generated overlay changes.
const VERSION: u32 = 2;
const AUDIO_LATENCY_MS: u32 = 100;
const STAMP: &str = "overlay.stamp";
const IMAGES: &str = "/var/lib/waydroid/images";
const OVERLAY: &str = "/var/lib/waydroid/overlay_rw";

fn fingerprint() -> Result<String> {
    let mut fp = format!("v{VERSION}");
    for img in ["system.img", "vendor.img"] {
        let m = fs::metadata(format!("{IMAGES}/{img}")).with_context(|| format!("missing {img}"))?;
        fp += &format!(" {img}:{}:{}", m.len(), m.mtime());
    }
    Ok(fp)
}

pub fn apply() -> Result<()> {
    let fp = fingerprint()?;
    let sys = format!("{OVERLAY}/system/system");
    // These two come from our image, not from Android's: always refresh them.
    install("/usr/lib/kiosk/libcap_shim.so", &format!("{sys}/lib64/libcap_shim.so"))?;
    install("/usr/lib/kiosk/lmkd", &format!("{sys}/bin/lmkd"))?;

    let sentinel = format!("{sys}/etc/init/bpfloader.rc");
    if config::stamp_matches(STAMP, &fp) && Path::new(&sentinel).exists() {
        info!("Compatibility overlay is up to date");
        return Ok(());
    }

    info!("Building compatibility overlay...");
    // Older versions left an /etc directory masking Android's symlink.
    let _ = fs::remove_dir_all(format!("{OVERLAY}/system/etc"));
    with_image("system.img", |root| {
        let etc = root.join("system/etc");
        let cgroups = etc.join("cgroups.json");
        if cgroups.exists() {
            write(&format!("{sys}/etc/cgroups.json"), &optional_controllers(&fs::read_to_string(cgroups)?)?)?;
        }
        rewrite_dir(&etc.join("init"), &format!("{sys}/etc/init"), |_| true)?;
        rewrite_dir(&etc.join("init/hw"), &format!("{sys}/etc/init/hw"), |n| n.starts_with("init.zygote"))
    })?;
    with_image("vendor.img", |root| {
        rewrite_dir(&root.join("etc/init"), &format!("{OVERLAY}/vendor/etc/init"), |_| true)
    })?;
    config::write_stamp(STAMP, &fp);
    Ok(())
}

fn install(src: &str, dst: &str) -> Result<()> {
    fs::create_dir_all(Path::new(dst).parent().unwrap())?;
    fs::copy(src, dst).with_context(|| format!("installing {dst}"))?;
    fs::set_permissions(dst, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn write(dst: &str, text: &str) -> Result<()> {
    fs::create_dir_all(Path::new(dst).parent().unwrap())?;
    fs::write(dst, text).with_context(|| format!("writing {dst}"))?;
    fs::set_permissions(dst, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

fn with_image(img: &str, f: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let dir = format!("{}/mnt-{img}", config::RUN_DIR);
    fs::create_dir_all(&dir)?;
    proc::run(&["mount", "-o", "ro", &format!("{IMAGES}/{img}"), &dir], proc::secs(30))?;
    let result = f(Path::new(&dir));
    if let Err(e) = proc::run(&["umount", "-l", &dir], proc::secs(10)) {
        warn!("{e:#}");
    }
    result
}

fn rewrite_dir(src: &Path, dst: &str, want: impl Fn(&str) -> bool) -> Result<()> {
    for entry in fs::read_dir(src).with_context(|| format!("reading {}", src.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".rc") || !want(&name) || !entry.path().is_file() {
            continue;
        }
        let text = String::from_utf8_lossy(&fs::read(entry.path())?).into_owned();
        write(&format!("{dst}/{name}"), &patch_rc(&name, &text))?;
    }
    Ok(())
}

/// Rewrite one init script: drop directives the nested container cannot
/// honour, and preload the capability shim where it is needed.
fn patch_rc(name: &str, text: &str) -> String {
    const UNSUPPORTED: &[&str] = &["capabilities", "critical", "task_profiles", "reboot_on_failure"];
    let zygote = name.starts_with("init.zygote");
    let mut out = String::with_capacity(text.len() + 256);
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or("");
        let second = words.next().unwrap_or("");
        let is_option = line.starts_with(char::is_whitespace);

        if name == "bpfloader.rc" && line.contains("exec_start bpfloader") {
            out += "    setprop bpf.progs_loaded 1\n";
        }
        if is_option && (UNSUPPORTED.contains(&first) || (first == "rlimit" && second == "rtprio")) {
            out += "    # ";
            out += line.trim_start();
        } else if name == "lmkd.rc" && is_option && first == "user" {
            // Without its capabilities only root may change OOM priorities.
            out += "    user root";
        } else if zygote && first == "priority" {
            out += "    priority 0";
        } else {
            out += line;
        }
        out.push('\n');

        if first == "service" && second == "vendor.audio-hal" {
            // By default PulseAudio gives Android a 1.3 s buffer, which the HAL
            // fills in bursts faster than apps can decode: gaps and cut sounds.
            out += &format!("    setenv PULSE_LATENCY_MSEC {AUDIO_LATENCY_MS}\n");
        }
        let shim = (first == "service")
            && ((name == "logd.rc" && second == "logd")
                || (name == "init.zygote64_32.rc" && second == "zygote"));
        if shim {
            out += "    setenv LD_PRELOAD /system/lib64/libcap_shim.so\n";
        }
    }
    out
}

/// Mark every cgroup controller optional: most do not exist on cgroup v2.
fn optional_controllers(text: &str) -> Result<String> {
    fn walk(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                m.values_mut().for_each(walk);
                if m.contains_key("Controller") {
                    m.insert("Optional".into(), "true".into());
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut v = serde_json::from_str(text).context("parsing cgroups.json")?;
    walk(&mut v);
    Ok(serde_json::to_string_pretty(&v)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_unsupported_options() {
        let rc = "service a /b\n    class core\n    capabilities NET_ADMIN\n    rlimit rtprio 10 10\n    rlimit nofile 9 9\n    task_profiles X\n    critical\n";
        let p = patch_rc("a.rc", rc);
        assert!(p.contains("    # capabilities NET_ADMIN\n"));
        assert!(p.contains("    # rlimit rtprio 10 10\n"));
        assert!(p.contains("    rlimit nofile 9 9\n"));
        assert!(p.contains("    # task_profiles X\n"));
        assert!(p.contains("    # critical\n"));
        assert!(!p.contains("LD_PRELOAD"));
    }

    #[test]
    fn zygote_gets_shim_and_priority() {
        let rc = "service zygote /system/bin/app_process64 -Xzygote\n    priority -20\n    critical window=60 target=zygote-fatal\n\nservice zygote_secondary /system/bin/app_process32\n    priority -20\n";
        let p = patch_rc("init.zygote64_32.rc", rc);
        assert_eq!(p.matches("LD_PRELOAD").count(), 1);
        assert_eq!(p.matches("    priority 0\n").count(), 2);
        assert!(p.contains("    # critical window"));
    }

    #[test]
    fn audio_hal_gets_fixed_latency() {
        let p = patch_rc("x.rc", "service vendor.audio-hal /vendor/bin/hw/a\n    class hal\n");
        assert!(p.starts_with("service vendor.audio-hal /vendor/bin/hw/a\n    setenv PULSE_LATENCY_MSEC 100\n    class hal\n"));
    }

    #[test]
    fn lmkd_runs_as_root() {
        let p = patch_rc("lmkd.rc", "service lmkd /system/bin/lmkd\n    user lmkd\n    group lmkd system\n");
        assert!(p.contains("    user root\n    group lmkd system\n"));
        assert!(patch_rc("logd.rc", "    user logd\n").contains("user logd"));
    }

    #[test]
    fn bpfloader_never_reboots() {
        let rc = "on load_bpf_programs\n    exec_start bpfloader\n\nservice bpfloader /system/bin/bpfloader\n    reboot_on_failure reboot,bpfloader-failed\n";
        let p = patch_rc("bpfloader.rc", rc);
        assert!(p.contains("    setprop bpf.progs_loaded 1\n    exec_start bpfloader\n"));
        assert!(p.contains("    # reboot_on_failure"));
    }

    #[test]
    fn controllers_become_optional() {
        let j = r#"{"Cgroups":[{"Controller":"cpu","Path":"/x"}],"Cgroups2":{"Path":"/y","Controllers":[{"Controller":"freezer"}]}}"#;
        let v: serde_json::Value = serde_json::from_str(&optional_controllers(j).unwrap()).unwrap();
        assert_eq!(v["Cgroups"][0]["Optional"], "true");
        assert_eq!(v["Cgroups2"]["Controllers"][0]["Optional"], "true");
        assert!(v["Cgroups2"].get("Optional").is_none());
    }
}
