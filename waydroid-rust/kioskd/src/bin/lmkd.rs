//! Stand-in for Android's low memory killer daemon. The real one needs memcg
//! controls that are unavailable in the nested container and would crash-loop.
//! This applies the OOM priorities ActivityManager sends and leaves killing to
//! the kernel. Statically linked: it runs inside Android.

use std::os::fd::RawFd;

const PROCPRIO: i32 = 1;
const GETKILLCNT: i32 = 4;

/// lmkd packets are arrays of big-endian (network order) 32-bit integers.
fn decode(buf: &[u8]) -> Vec<i32> {
    buf.chunks_exact(4).map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect()
}

fn handle(packet: &[i32]) -> Option<Vec<u8>> {
    match packet {
        [PROCPRIO, pid, _uid, adj, ..] if *pid > 0 && (-1000..=1000).contains(adj) => {
            let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), adj.to_string());
            None
        }
        [GETKILLCNT, ..] => Some([GETKILLCNT, 0].iter().flat_map(|v: &i32| v.to_be_bytes()).collect()),
        _ => None,
    }
}

fn listen_socket() -> RawFd {
    if let Some(fd) = std::env::var("ANDROID_SOCKET_lmkd").ok().and_then(|v| v.parse().ok()) {
        return fd;
    }
    let path = b"/dev/socket/lmkd\0";
    unsafe {
        libc::unlink(path.as_ptr().cast());
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0);
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as _;
        for (d, s) in addr.sun_path.iter_mut().zip(path) {
            *d = *s as _;
        }
        let len = std::mem::size_of_val(&addr) as libc::socklen_t;
        if fd < 0 || libc::bind(fd, (&raw const addr).cast(), len) < 0 {
            eprintln!("lmkd: cannot bind socket: {}", std::io::Error::last_os_error());
            std::process::exit(1);
        }
        libc::chmod(path.as_ptr().cast(), 0o666);
        fd
    }
}

fn main() {
    // init runs `lmkd --reinit` after boot; a second instance would replace
    // the socket of the running one.
    if std::env::args().len() > 1 {
        return;
    }
    let listener = listen_socket();
    if unsafe { libc::listen(listener, 16) } < 0 {
        eprintln!("lmkd: listen failed: {}", std::io::Error::last_os_error());
        std::process::exit(1);
    }
    let pollfd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut fds = vec![pollfd(listener)];
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            std::process::exit(1);
        }
        let accept = fds[0].revents != 0;
        let mut closed = Vec::new();
        for p in fds.iter().skip(1).filter(|p| p.revents != 0) {
            let mut buf = [0u8; 256];
            let n = unsafe { libc::read(p.fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                closed.push(p.fd);
            } else if let Some(reply) = handle(&decode(&buf[..n as usize])) {
                unsafe { libc::write(p.fd, reply.as_ptr().cast(), reply.len()) };
            }
        }
        fds.retain(|p| !closed.contains(&p.fd));
        for fd in closed {
            unsafe { libc::close(fd) };
        }
        if accept {
            let fd = unsafe { libc::accept(listener, std::ptr::null_mut(), std::ptr::null_mut()) };
            if fd >= 0 {
                fds.push(pollfd(fd));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_network_order() {
        assert_eq!(decode(&[0, 0, 0, 1, 0, 0, 1, 0, 0xff, 0xff, 0xff, 0xff]), [1, 256, -1]);
    }

    #[test]
    fn replies_to_kill_count_only() {
        assert_eq!(handle(&[GETKILLCNT, 0, 0]).unwrap(), [0, 0, 0, 4, 0, 0, 0, 0]);
        assert!(handle(&[3]).is_none());
        assert!(handle(&[]).is_none());
    }
}
