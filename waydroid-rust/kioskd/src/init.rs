//! Minimal PID 1. Kept separate from the supervisor so that reaping orphans
//! with waitpid(-1) can never steal the exit status of a supervised child.

use std::os::unix::process::CommandExt;
use std::process::Command;

unsafe fn sigset(signals: &[i32]) -> libc::sigset_t {
    let mut set = std::mem::zeroed();
    libc::sigemptyset(&mut set);
    for s in signals {
        libc::sigaddset(&mut set, *s);
    }
    set
}

pub fn run() -> i32 {
    unsafe {
        let set = sigset(&[libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD]);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());

        let mut cmd = Command::new("/proc/self/exe");
        cmd.arg("run");
        cmd.pre_exec(|| {
            let empty = sigset(&[]);
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            Ok(())
        });
        let main_pid = match cmd.spawn() {
            Ok(c) => c.id() as i32,
            Err(e) => {
                eprintln!("cannot start supervisor: {e}");
                return 1;
            }
        };

        loop {
            let mut sig = 0;
            if libc::sigwait(&set, &mut sig) != 0 {
                continue;
            }
            if sig != libc::SIGCHLD {
                libc::kill(main_pid, libc::SIGTERM);
                continue;
            }
            loop {
                let mut status = 0;
                let pid = libc::waitpid(-1, &mut status, libc::WNOHANG);
                if pid <= 0 {
                    break;
                }
                if pid == main_pid {
                    return if libc::WIFEXITED(status) {
                        libc::WEXITSTATUS(status)
                    } else {
                        128 + libc::WTERMSIG(status)
                    };
                }
            }
        }
    }
}
