//! Runs as Cage's client: waits for the container service, then *becomes* the
//! Waydroid session, so Cage exits exactly when the session does.

use crate::{config::RUN_DIR, proc};
use std::{os::unix::process::CommandExt, path::Path, process::Command};

pub fn container_ready_flag() -> String {
    format!("{RUN_DIR}/container-ready")
}

pub fn run() -> i32 {
    let flag = container_ready_flag();
    if !proc::wait_for(proc::secs(60), proc::millis(50), || Path::new(&flag).exists()) {
        warn!("Waydroid container service never became ready");
        return 1;
    }
    let err = Command::new("waydroid").args(["session", "start"]).env_remove("LD_PRELOAD").exec();
    warn!("cannot start Waydroid session: {err}");
    1
}
