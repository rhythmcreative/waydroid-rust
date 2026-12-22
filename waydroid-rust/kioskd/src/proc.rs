//! Process helpers. Every external command has a deadline: a hung `lxc-attach`
//! or `pactl` must never be able to freeze the supervisor.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

pub fn install_signal_handlers() {
    let handler = on_signal as extern "C" fn(libc::c_int);
    unsafe {
        libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
        libc::signal(libc::SIGINT, handler as libc::sighandler_t);
    }
}

pub fn stopping() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Sleep that ends early on shutdown. Returns false when stopping.
pub fn sleep(d: Duration) -> bool {
    let end = Instant::now() + d;
    while !stopping() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
    false
}

/// Poll `ready` until it is true, the deadline passes or we are stopping.
pub fn wait_for(timeout: Duration, step: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    loop {
        if ready() {
            return true;
        }
        if Instant::now() >= end || !sleep(step) {
            return false;
        }
    }
}

pub fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}
pub fn millis(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[derive(Debug)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

fn drain(mut r: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).trim().to_string());
    });
    rx
}

pub fn output(cmd: &mut Command, timeout: Duration) -> Result<Output> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {name}"))?;
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let end = Instant::now() + timeout;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} timed out after {}s", timeout.as_secs());
        }
        std::thread::sleep(millis(5));
    };
    // A daemonised grandchild may keep the pipes open: do not wait for it.
    Ok(Output {
        ok: status.success(),
        stdout: out.recv_timeout(secs(1)).unwrap_or_default(),
        stderr: err.recv_timeout(millis(200)).unwrap_or_default(),
    })
}

/// Run and fail on a non-zero exit status.
pub fn run(argv: &[&str], timeout: Duration) -> Result<String> {
    let o = output(Command::new(argv[0]).args(&argv[1..]), timeout)?;
    if !o.ok {
        bail!("{} failed: {}", argv.join(" "), if o.stderr.is_empty() { &o.stdout } else { &o.stderr });
    }
    Ok(o.stdout)
}

/// A supervised long-running child.
pub struct Service {
    pub name: &'static str,
    child: Child,
}

impl Service {
    pub fn spawn(name: &'static str, cmd: &mut Command) -> Result<Self> {
        let child = cmd.stdin(Stdio::null()).spawn().with_context(|| format!("cannot start {name}"))?;
        Ok(Self { name, child })
    }

    pub fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(s)) => Some(s.to_string()),
            Err(e) => Some(e.to_string()),
        }
    }

    /// SIGTERM, then SIGKILL if it is still alive after `grace`.
    pub fn stop(&mut self, grace: Duration) {
        if self.exited().is_some() {
            return;
        }
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let end = Instant::now() + grace;
        while Instant::now() < end {
            if self.exited().is_some() {
                return;
            }
            std::thread::sleep(millis(50));
        }
        warn!("{} did not stop in time, killing it", self.name);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_status() {
        assert_eq!(run(&["sh", "-c", "echo hi"], secs(5)).unwrap(), "hi");
        assert!(run(&["false"], secs(5)).is_err());
    }

    #[test]
    fn kills_hung_commands() {
        let t = Instant::now();
        assert!(run(&["sleep", "30"], millis(200)).is_err());
        assert!(t.elapsed() < secs(3));
    }

    #[test]
    fn background_grandchild_does_not_block() {
        let t = Instant::now();
        assert!(run(&["sh", "-c", "sleep 20 & echo ok"], secs(5)).is_ok());
        assert!(t.elapsed() < secs(4));
    }
}
