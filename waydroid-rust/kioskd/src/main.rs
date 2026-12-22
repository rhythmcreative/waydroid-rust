//! kioskd: boots and supervises Cage + Waydroid + Kiosk Satellite.
//!
//! * PID 1            -> minimal init: reaps zombies and forwards signals
//! * `kioskd run`     -> the supervisor
//! * `kioskd session` -> executed inside Cage; becomes the Waydroid session

#[macro_use]
mod log;
mod android;
mod apk;
mod audio;
mod config;
mod firewall;
mod init;
mod mdns;
mod patches;
mod prefs;
mod proc;
mod proxy;
mod session;
mod supervisor;
mod waydroid;

fn main() {
    let code = match std::env::args().nth(1).as_deref() {
        Some("session") => session::run(),
        Some("run") => supervisor::run(),
        None if std::process::id() == 1 => init::run(),
        None => supervisor::run(),
        Some(other) => {
            eprintln!("unknown command: {other} (expected: run | session)");
            2
        }
    };
    std::process::exit(code);
}
