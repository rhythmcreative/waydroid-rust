//! Boot sequence and health supervision.

use crate::config::{Options, RUN_DIR, STATE_DIR};
use crate::proc::{self, millis, secs, Service};
use crate::{android, apk, audio, firewall, mdns, patches, prefs, proxy, session, waydroid};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

const DBUS_SOCKET: &str = "/run/dbus/system_bus_socket";
const SEATD_SOCKET: &str = "/run/seatd.sock";
const XDG_RUNTIME_DIR: &str = "/run/user/0";
/// Give up (and let Home Assistant's watchdog decide) after this many
/// consecutive failed starts.
const MAX_FAILURES: u32 = 6;

pub fn run() -> i32 {
    proc::install_signal_handlers();
    info!("Waydroid Rust {}", env!("CARGO_PKG_VERSION"));
    let o = Arc::new(Options::load());
    if protected() {
        warn!("Protection mode is on, so the add-on cannot use the screen or run Android.");
        warn!("Turn it off in the Info tab of the add-on and start it again.");
        return 1;
    }
    if let Err(e) = prepare_once() {
        warn!("{e:#}");
        return 1;
    }

    // Independent of Android's life cycle, so they survive its restarts.
    if o.remote_admin_port > 0 {
        proxy::spawn(o.remote_admin_port, vec![o.remote_admin_port], "Remote admin");
    }
    if o.esphome_api_port > 0 {
        proxy::spawn(o.esphome_api_port, esphome_ports(o.esphome_api_port), "ESPHome API");
    }

    let mut failures = 0;
    let mut announced = false;
    let code = loop {
        let started = Instant::now();
        let mut stack = Stack::default();
        let result = stack.start(&o).and_then(|()| {
            if !announced {
                mdns::spawn((*o).clone());
                announced = true;
            }
            stack.supervise(&o)
        });
        stack.stop();
        if proc::stopping() {
            break 0;
        }
        let Err(e) = result else { continue };
        failures = if started.elapsed() > secs(900) { 1 } else { failures + 1 };
        warn!("{e:#}");
        if failures >= MAX_FAILURES {
            warn!("giving up after {failures} failed starts");
            break 1;
        }
        let delay = secs(2 << failures);
        info!("Restarting in {}s (attempt {})", delay.as_secs(), failures + 1);
        proc::sleep(delay);
    };
    firewall::remove();
    info!("Stopped");
    code
}

/// With Protection mode on, Docker denies the devices we need. Opening the loop
/// control node tells the cases apart before anything is downloaded.
fn protected() -> bool {
    fs::File::open("/dev/loop-control").is_err_and(|e| e.raw_os_error() == Some(libc::EPERM))
}

/// The app's own ports are tried as well, whatever the host port is.
fn esphome_ports(host: u16) -> Vec<u16> {
    let mut ports = vec![host];
    ports.extend([6055, 6053].iter().filter(|p| **p != host));
    ports
}

fn prepare_once() -> Result<()> {
    for dir in [STATE_DIR, RUN_DIR, "/run/dbus", "/run/user/0/pulse"] {
        fs::create_dir_all(dir).with_context(|| format!("creating {dir}"))?;
    }
    proc::run(&["chmod", "0700", XDG_RUNTIME_DIR, "/run/user/0/pulse"], secs(5))?;
    waydroid::mount_storage()?;
    waydroid::setup_binder()?;
    // Waydroid mounts this into Android at startup.
    let link = "/run/user/0/pulse/native";
    let _ = fs::remove_file(link);
    std::os::unix::fs::symlink("/run/audio/pulse.sock", link)?;
    // Android's services do not run as root.
    let nodes = "chmod a+rw /dev/dri/* /dev/binderfs/*binder /dev/uinput /dev/input/* 2>/dev/null; true";
    proc::run(&["sh", "-c", nodes], secs(10))?;
    Ok(())
}

#[derive(Default)]
struct Stack {
    /// In start order; stopped in reverse.
    services: Vec<Service>,
}

impl Stack {
    fn spawn(&mut self, name: &'static str, cmd: &mut Command) -> Result<()> {
        self.services.push(Service::spawn(name, cmd)?);
        Ok(())
    }

    fn check(&mut self) -> Result<()> {
        for s in &mut self.services {
            if let Some(status) = s.exited() {
                bail!("{} stopped unexpectedly ({status})", s.name);
            }
        }
        Ok(())
    }

    /// Wait for a condition while making sure nothing has died meanwhile.
    fn wait(&mut self, what: &str, timeout: u64, step: u64, mut ready: impl FnMut() -> bool) -> Result<()> {
        let mut died = None;
        let ok = proc::wait_for(secs(timeout), millis(step), || {
            died = self.check().err();
            died.is_some() || ready()
        });
        match died {
            Some(e) => Err(e),
            None if ok => Ok(()),
            None if proc::stopping() => bail!("stopping"),
            None => bail!("{what} not ready after {timeout}s"),
        }
    }

    fn start(&mut self, o: &Arc<Options>) -> Result<()> {
        waydroid::clean_leftovers();
        let _ = fs::remove_file(session::container_ready_flag());
        for f in ["/run/dbus/pid", "/run/dbus/dbus.pid", DBUS_SOCKET, SEATD_SOCKET] {
            let _ = fs::remove_file(f);
        }
        if let Ok(dir) = fs::read_dir(XDG_RUNTIME_DIR) {
            for f in dir.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("wayland-")) {
                let _ = fs::remove_file(f.path());
            }
        }

        // Neither blocks the boot.
        let opts = o.clone();
        std::thread::spawn(move || audio::wait_and_route(&opts));
        std::thread::spawn(firewall::apply);

        self.spawn("dbus", Command::new("dbus-daemon").args(["--system", "--nofork", "--nopidfile"]))?;
        self.spawn("seatd", Command::new("seatd").args(["-g", "video", "-l", "error"]).env("SEATD_VTBOUND", "0"))?;
        self.wait("D-Bus", 15, 20, || Path::new(DBUS_SOCKET).exists())?;

        waydroid::ensure_initialized()?;
        waydroid::write_properties(o)?;

        // The compositor is slow to load from cold storage: overlap it with
        // the overlay check and the container service.
        self.wait("seatd", 15, 20, || Path::new(SEATD_SOCKET).exists())?;
        self.start_cage()?;
        patches::apply()?;
        self.spawn("waydroid container", Command::new("waydroid").args(["container", "start"]))?;
        self.wait("Waydroid container service", 60, 100, container_service_ready)?;
        fs::write(session::container_ready_flag(), "")?;

        self.wait("Android container", 90, 200, || android::container_state() == "RUNNING")?;
        info!("Android is starting");
        // A first boot has to build caches and can take minutes.
        self.wait("Android", 600, 400, android::booted)?;
        info!("Android booted");
        Ok(())
    }

    fn start_cage(&mut self) -> Result<()> {
        let mut cmd = Command::new("cage");
        cmd.args(["-s", "--", "/usr/local/bin/kioskd", "session"])
            .env("XDG_RUNTIME_DIR", XDG_RUNTIME_DIR)
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={DBUS_SOCKET}"))
            .env("SEATD_SOCK", SEATD_SOCKET)
            .env("LIBSEAT_BACKEND", "seatd")
            .env("LD_PRELOAD", "/usr/lib/kiosk/libcage_root_bypass.so")
            .env("WLR_BACKENDS", "drm,libinput")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_NO_HARDWARE_CURSORS", "1")
            .env("WLR_RENDERER", "gles2")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY");
        match kms_card() {
            Some(card) => {
                cmd.env("WLR_DRM_DEVICES", card);
            }
            None => warn!("no display connector found; is a screen plugged in?"),
        }
        if Path::new("/dev/dri/renderD128").exists() {
            cmd.env("WLR_RENDER_DRM_DEVICE", "/dev/dri/renderD128");
        }
        self.spawn("cage", &mut cmd)
    }

    /// Everything after boot. Returns only on failure or shutdown.
    fn supervise(&mut self, o: &Arc<Options>) -> Result<()> {
        // eth0 may get its address a moment after boot; never wait for it here.
        std::thread::spawn(|| {
            proc::wait_for(secs(30), millis(500), || android::configure_network().is_ok());
        });
        audio::link_android_socket();
        let mut pulse = audio::socket_id();
        android::configure_system();
        android::set_orientation(&o.display_orientation, native_landscape(o));

        let present = apk::installed()?;
        if present && o.auto_launch_kiosk {
            prefs::apply_defaults();
            apk::launch()?;
            info!("Kiosk Satellite launched");
        }

        // Updates happen behind the running app: the network must never delay
        // the kiosk from appearing.
        let opts = o.clone();
        let background = std::thread::spawn(move || post_boot(&opts, present));

        let mut offline = 0;
        let mut missing = 0;
        let mut no_answer = 0;
        while proc::sleep(secs(5)) {
            self.check()?;

            let now = audio::socket_id();
            if now.is_some() && now != pulse {
                audio::recover(o);
                pulse = now;
            }

            match apk::running() {
                None => {
                    no_answer += 1;
                    missing = 0;
                    if no_answer >= 6 {
                        bail!("Android stopped responding");
                    }
                }
                Some(true) => (missing, no_answer) = (0, 0),
                Some(false) => {
                    no_answer = 0;
                    missing += 1;
                    // Not while (re)installing, which legitimately stops it.
                    if o.keep_alive && o.auto_launch_kiosk && missing >= 2 && background.is_finished() {
                        info!("Kiosk Satellite is not running, relaunching");
                        if let Err(e) = apk::launch() {
                            warn!("{e:#}");
                        }
                        missing = 0;
                    }
                }
            }
            match android::configure_network() {
                Ok(()) => offline = 0,
                Err(e) => {
                    offline += 1;
                    if offline == 12 {
                        warn!("Android has had no network for a minute: {e:#}");
                    }
                }
            }
        }
        Ok(())
    }

    fn stop(&mut self) {
        if self.services.is_empty() {
            return;
        }
        info!("Stopping...");
        // Flush app settings to disk before the container is killed.
        if android::container_state() == "RUNNING" {
            let _ = android::sh(android::User::Root, "sync", secs(5));
        }
        for s in self.services.iter_mut().rev() {
            // The container service tears down LXC, network and mounts.
            s.stop(secs(if s.name == "waydroid container" { 12 } else { 2 }));
        }
        self.services.clear();
        waydroid::clean_leftovers();
    }
}

fn post_boot(o: &Options, present: bool) {
    audio::set_android_volume(o);
    let mut delay = 5;
    loop {
        match apk::update(o, present) {
            Ok(changed) => {
                if changed && o.auto_launch_kiosk {
                    match apk::launch() {
                        Ok(()) => info!("Kiosk Satellite launched"),
                        Err(e) => warn!("{e:#}"),
                    }
                }
                break;
            }
            Err(e) => {
                warn!("app update: {e:#}");
                // Without the app there is nothing to show: keep trying.
                if present {
                    break;
                }
            }
        }
        if !proc::sleep(secs(delay)) {
            return;
        }
        delay = (delay * 2).min(300);
    }
    if proc::sleep(secs(60)) {
        apk::optimize();
    }
}

fn container_service_ready() -> bool {
    proc::run(
        &[
            "dbus-send", "--system", "--print-reply=literal", "--dest=org.freedesktop.DBus",
            "/org/freedesktop/DBus", "org.freedesktop.DBus.NameHasOwner", "string:id.waydro.Container",
        ],
        secs(5),
    )
    .is_ok_and(|o| o.contains("true"))
}

fn connectors() -> Vec<(String, std::path::PathBuf)> {
    let mut v: Vec<_> = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let card = name.split_once('-').filter(|(c, _)| c.starts_with("card"))?.0.to_string();
            Some((card, e.path()))
        })
        .collect();
    v.sort();
    v
}

/// The scanout device: prefer one with a connected screen (card1 on the Pi 5).
fn kms_card() -> Option<String> {
    let all = connectors();
    let connected = |p: &Path| fs::read_to_string(p.join("status")).is_ok_and(|s| s.trim() == "connected");
    all.iter().find(|(_, p)| connected(p)).or(all.first()).map(|(c, _)| format!("/dev/dri/{c}"))
}

fn native_landscape(o: &Options) -> bool {
    if o.display_width > 0 && o.display_height > 0 {
        return o.display_width >= o.display_height;
    }
    let mode = connectors().iter().find_map(|(_, p)| {
        let modes = fs::read_to_string(p.join("modes")).ok()?;
        let (w, h) = modes.lines().next()?.split_once('x')?;
        let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
        Some((digits(w)?, digits(h)?))
    });
    mode.is_none_or(|(w, h)| w >= h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esphome_candidates_have_no_duplicates() {
        assert_eq!(esphome_ports(6056), [6056, 6055, 6053]);
        assert_eq!(esphome_ports(6055), [6055, 6053]);
    }

    #[test]
    fn stack_notices_dead_services() {
        let mut s = Stack::default();
        s.spawn("true", &mut Command::new("true")).unwrap();
        assert!(s.wait("never", 5, 10, || false).unwrap_err().to_string().contains("true stopped"));
    }
}
