//! Waydroid host-side preparation: storage, binder, images and properties.

use crate::{android::LXC_CONFIG, config::Options, proc};
use anyhow::{bail, Result};
use std::fs;
use std::path::Path;

const CFG: &str = "/var/lib/waydroid/waydroid.cfg";
const BASE_PROP: &str = "/var/lib/waydroid/waydroid_base.prop";
const TEMPLATE: &str = "/usr/lib/waydroid/data/configs/config_base";

pub fn mount_storage() -> Result<()> {
    for (src, dst) in
        [("/data/waydroid", "/var/lib/waydroid"), ("/data/waydroid_user", "/root/.local/share/waydroid")]
    {
        fs::create_dir_all(src)?;
        fs::create_dir_all(dst)?;
        if !is_mounted(dst) {
            proc::run(&["mount", "--bind", src, dst], proc::secs(10))?;
        }
    }
    for path in ["/sys/fs/cgroup", "/proc/sys", "/dev"] {
        if let Err(e) = proc::run(&["mount", "-o", "remount,rw", path], proc::secs(10)) {
            warn!("{e:#}");
        }
    }
    let _ = fs::write("/proc/sys/net/ipv4/ip_unprivileged_port_start", "0");
    Ok(())
}

fn is_mounted(path: &str) -> bool {
    fs::read_to_string("/proc/self/mounts")
        .is_ok_and(|m| m.lines().any(|l| l.split(' ').nth(1) == Some(path)))
}

pub fn setup_binder() -> Result<()> {
    if !Path::new("/dev/binderfs/binder").exists() && !Path::new("/dev/binder").exists() {
        let _ = proc::run(&["modprobe", "binder_linux"], proc::secs(10));
        fs::create_dir_all("/dev/binderfs")?;
        if let Err(e) = proc::run(&["mount", "-t", "binder", "binder", "/dev/binderfs"], proc::secs(10)) {
            bail!("the host kernel has no usable binder support, or Protection mode is still on: {e:#}");
        }
    }
    for node in ["binder", "vndbinder", "hwbinder"] {
        let (target, link) = (format!("/dev/binderfs/{node}"), format!("/dev/{node}"));
        if Path::new(&target).exists() && !Path::new(&link).exists() {
            let _ = fs::remove_file(&link);
            let _ = std::os::unix::fs::symlink(&target, &link);
        }
    }
    Ok(())
}

/// Download images / create the LXC config on first run.
pub fn ensure_initialized() -> Result<()> {
    patch_lxc_config(TEMPLATE)?;
    let have_images = || {
        ["system.img", "vendor.img"].iter().all(|i| Path::new("/var/lib/waydroid/images").join(i).exists())
    };
    if !(Path::new(LXC_CONFIG).exists() && Path::new(CFG).exists() && have_images()) {
        info!("First start: downloading Android images (about 1 GB, this can take several minutes)...");
        if !have_images() {
            // waydroid.cfg remembers the last image date and would skip the
            // download, e.g. after restoring a backup (images are excluded).
            let _ = fs::remove_file(CFG);
        }
        let mut cmd = std::process::Command::new("waydroid");
        cmd.args(["init", "-s", "VANILLA", "-f"]);
        let mut init = proc::Service::spawn("waydroid init", &mut cmd)?;
        let done = proc::wait_for(proc::secs(3600), proc::millis(500), || init.exited().is_some());
        init.stop(proc::secs(3));
        if !done || !have_images() || !Path::new(LXC_CONFIG).exists() {
            bail!("Waydroid initialization did not finish; check the internet connection");
        }
        info!("Android images ready");
    }
    patch_lxc_config(LXC_CONFIG)
}

fn patch_lxc_config(path: &str) -> Result<()> {
    let old = fs::read_to_string(path)?;
    let new = lxc_config(&old, Path::new("/run/audio").is_dir());
    if new != old {
        fs::write(path, new)?;
    }
    Ok(())
}

fn lxc_config(text: &str, audio: bool) -> String {
    // The directory (not the socket) is mounted, so a PulseAudio restart, which
    // creates a new socket inode, stays visible inside Android.
    const AUDIO: &str = "lxc.mount.entry = /run/audio run/audio none rbind,create=dir 0 0";
    let mut out: Vec<String> = text
        .lines()
        .filter(|l| {
            // The last two were written by v1.0.29/30 and prevent startup.
            *l != AUDIO
                && !l.starts_with("lxc.mount.entry = /proc/asound")
                && !l.starts_with("lxc.mount.entry = /dev/snd")
        })
        .map(|l| {
            l.replace("cgroup:ro", "cgroup:rw")
                .replace("lxc.hook.post-stop = /dev/null", "lxc.hook.post-stop = /bin/true")
        })
        .collect();
    if audio {
        out.push(AUDIO.into());
    }
    out.join("\n") + "\n"
}

/// Properties we own. `None` removes a value set by an earlier configuration.
fn properties(o: &Options) -> Vec<(&'static str, Option<String>)> {
    let positive = |v: u32| (v > 0).then(|| v.to_string());
    vec![
        // The boot animation kept the screen busy ~11 s after Android was ready.
        ("debug.sf.nobootanimation", Some("1".into())),
        ("persist.waydroid.width", positive(o.display_width)),
        ("persist.waydroid.height", positive(o.display_height)),
        ("ro.sf.lcd_density", positive(o.display_dpi)),
    ]
}

/// `waydroid prop set` only works against a running session, so properties
/// needed at boot are written to the files Waydroid builds its config from.
pub fn write_properties(o: &Options) -> Result<()> {
    let props = properties(o);
    let cfg = fs::read_to_string(CFG)?;
    let new = set_cfg_properties(&cfg, &props);
    if new != cfg {
        fs::write(CFG, new)?;
    }
    let base = fs::read_to_string(BASE_PROP)?;
    let new = set_props(&base, "=", &props);
    if new != base {
        fs::write(BASE_PROP, new)?;
    }
    Ok(())
}

fn set_props(text: &str, sep: &str, props: &[(&str, Option<String>)]) -> String {
    let mut out: String = text
        .lines()
        .filter(|l| {
            let key = l.split('=').next().unwrap_or("").trim();
            !l.trim().is_empty() && !props.iter().any(|(k, _)| *k == key)
        })
        .map(|l| format!("{l}\n"))
        .collect();
    for (k, v) in props {
        if let Some(v) = v {
            out += &format!("{k}{sep}{v}\n");
        }
    }
    out
}

fn set_cfg_properties(cfg: &str, props: &[(&str, Option<String>)]) -> String {
    const SECTION: &str = "[properties]";
    let (head, rest) = cfg.split_once(SECTION).unwrap_or((cfg, ""));
    // Anything after the next section header belongs to that section.
    let (body, tail) = match rest.find("\n[") {
        Some(i) => rest.split_at(i + 1),
        None => (rest, ""),
    };
    let body = set_props(body, " = ", props);
    format!("{}\n\n{SECTION}\n{body}{}{tail}", head.trim_end(), if tail.is_empty() { "" } else { "\n" })
}

/// Remove whatever a crashed run left behind so the next start is clean.
pub fn clean_leftovers() {
    let state = crate::android::container_state();
    if state == "RUNNING" || state == "FROZEN" {
        let _ = proc::run(&["lxc-stop", "-P", crate::android::LXC_PATH, "-n", "waydroid", "-k"], proc::secs(15));
    }
    if Path::new("/run/waydroid-lxc/network_up").exists() {
        let _ = proc::run(&["/usr/lib/waydroid/data/scripts/waydroid-net.sh", "stop"], proc::secs(15));
    }
    let _ = fs::remove_dir_all("/run/waydroid-lxc");
    for _ in 0..4 {
        if !is_mounted("/var/lib/waydroid/rootfs") {
            break;
        }
        let _ = proc::run(&["umount", "-R", "-l", "/var/lib/waydroid/rootfs"], proc::secs(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(w: u32) -> Vec<(&'static str, Option<String>)> {
        properties(&Options { display_width: w, ..Default::default() })
    }

    #[test]
    fn cfg_properties_are_idempotent_and_removable() {
        let cfg = "[waydroid]\narch = arm64\n\n[properties]\nuser.key = 1\n\n";
        let a = set_cfg_properties(cfg, &opts(1024));
        assert!(a.starts_with("[waydroid]\narch = arm64\n\n[properties]\nuser.key = 1\n"));
        assert!(a.contains("persist.waydroid.width = 1024\n"));
        assert_eq!(a, set_cfg_properties(&a, &opts(1024)));
        assert!(!set_cfg_properties(&a, &opts(0)).contains("persist.waydroid.width"));
    }

    #[test]
    fn cfg_without_or_with_following_section() {
        assert!(set_cfg_properties("[waydroid]\na = 1\n", &opts(0)).contains("[properties]\ndebug.sf"));
        let c = set_cfg_properties("[properties]\nx = 1\n\n[other]\ny = 2\n", &opts(0));
        assert!(c.find("nobootanimation").unwrap() < c.find("[other]").unwrap());
        assert!(c.ends_with("[other]\ny = 2\n"));
        assert_eq!(c, set_cfg_properties(&c, &opts(0)));
    }

    #[test]
    fn lxc_config_is_idempotent() {
        let t = "lxc.mount.auto = cgroup:ro sys:ro proc\nlxc.hook.post-stop = /dev/null\nlxc.mount.entry = /dev/snd dev/snd none bind 0 0\n";
        let a = lxc_config(t, true);
        assert!(a.contains("cgroup:rw") && a.contains("/bin/true") && !a.contains("/dev/snd"));
        assert_eq!(a.matches("/run/audio run/audio").count(), 1);
        assert_eq!(a, lxc_config(&a, true));
    }
}
