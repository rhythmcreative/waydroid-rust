//! Talking to the running Android container.
//!
//! `waydroid shell` boots a Python interpreter per call (~200 ms); calling
//! lxc-attach directly costs ~25 ms. Commands are also batched into a single
//! script wherever possible.

use crate::proc::{self, Output};
use anyhow::{bail, Result};
use std::process::Command;
use std::time::Duration;

pub const LXC_PATH: &str = "/var/lib/waydroid/lxc";
pub const LXC_CONFIG: &str = "/var/lib/waydroid/lxc/waydroid/config";

#[derive(Clone, Copy)]
pub enum User {
    Root,
    Shell,
}

pub fn exec(user: User, script: &str, timeout: Duration) -> Result<Output> {
    let mut c = Command::new("lxc-attach");
    c.args(["-P", LXC_PATH, "-n", "waydroid", "--clear-env"]);
    for var in [
        "PATH=/product/bin:/apex/com.android.runtime/bin:/apex/com.android.art/bin:/system_ext/bin:/system/bin:/system/xbin:/vendor/bin",
        "ANDROID_ROOT=/system",
        "ANDROID_DATA=/data",
        "ANDROID_STORAGE=/storage",
        "ANDROID_ART_ROOT=/apex/com.android.art",
        "ANDROID_I18N_ROOT=/apex/com.android.i18n",
        "ANDROID_TZDATA_ROOT=/apex/com.android.tzdata",
        "ANDROID_RUNTIME_ROOT=/apex/com.android.runtime",
    ] {
        c.args(["--set-var", var]);
    }
    if let User::Shell = user {
        c.args(["--uid=2000", "--gid=2000"]);
    }
    c.args(["--", "/system/bin/sh", "-c", script]);
    proc::output(&mut c, timeout)
}

/// Run a script and return stdout, failing on a non-zero status.
pub fn sh(user: User, script: &str, timeout: Duration) -> Result<String> {
    let o = exec(user, script, timeout)?;
    if !o.ok {
        bail!("Android command failed: {} {}", o.stderr, o.stdout);
    }
    Ok(o.stdout)
}

/// Best effort variant for optional tweaks: logs instead of failing.
pub fn try_sh(user: User, what: &str, script: &str, timeout: Duration) {
    if let Err(e) = sh(user, script, timeout) {
        warn!("{what}: {e:#}");
    }
}

fn lxc_info(flag: &str) -> Option<String> {
    proc::run(&["lxc-info", "-P", LXC_PATH, "-n", "waydroid", flag, "-H"], proc::secs(5)).ok()
}

pub fn container_state() -> String {
    lxc_info("-s").unwrap_or_else(|| "UNKNOWN".into())
}

/// PID (in our namespace) of Android's init.
pub fn init_pid() -> Option<i32> {
    lxc_info("-p")?.parse().ok().filter(|p| *p > 0)
}

pub fn booted() -> bool {
    exec(User::Root, "getprop sys.boot_completed", proc::secs(5)).is_ok_and(|o| o.stdout == "1")
}

/// Android's own policy routing is not set up by ConnectivityService on the
/// veth, so route everything through the main table. Idempotent.
const NETWORK: &str = r#"
ip rule | grep -q '^1:.*lookup main' || ip rule add pref 1 from all lookup main
ip route show table main | grep -q '^default' || ip route add default via 192.168.240.1 dev eth0
"#;

pub fn configure_network() -> Result<()> {
    sh(User::Root, NETWORK, proc::secs(10)).map(|_| ())
}

pub fn configure_system() {
    try_sh(
        User::Root,
        "container setup",
        "mount -o remount,rw /sys/fs/cgroup 2>/dev/null
         echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start 2>/dev/null
         setprop waydroid.active_apps Waydroid",
        proc::secs(10),
    );
    try_sh(
        User::Shell,
        "Android settings",
        "settings put global private_dns_mode off
         settings put global device_provisioned 1
         settings put secure user_setup_complete 1
         settings put secure lockscreen.disabled 1
         settings put global stay_on_while_plugged_in 3
         settings put system screen_off_timeout 2147483647
         settings put global hide_error_dialogs 1
         settings put global anr_show_background 0
         input keyevent KEYCODE_WAKEUP
         wm dismiss-keyguard",
        proc::secs(60),
    );
}

/// Android `wm user-rotation` value (quarter turns from the native panel
/// orientation) for a requested orientation.
pub fn rotation(orientation: &str, native_landscape: bool) -> Option<u8> {
    let order = if native_landscape {
        ["landscape", "portrait", "reverse-landscape", "reverse-portrait"]
    } else {
        ["portrait", "landscape", "reverse-portrait", "reverse-landscape"]
    };
    order.iter().position(|o| *o == orientation).map(|i| i as u8)
}

pub fn set_orientation(orientation: &str, native_landscape: bool) {
    let script = match rotation(orientation, native_landscape) {
        Some(r) => format!("wm user-rotation lock {r} || wm set-user-rotation lock {r}"),
        None => return,
    };
    try_sh(User::Shell, "display orientation", &script, proc::secs(15));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_is_relative_to_panel() {
        assert_eq!(rotation("landscape", true), Some(0));
        assert_eq!(rotation("portrait", true), Some(1));
        assert_eq!(rotation("portrait", false), Some(0));
        assert_eq!(rotation("reverse-landscape", false), Some(3));
        assert_eq!(rotation("auto", true), None);
    }
}
