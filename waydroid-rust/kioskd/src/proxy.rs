//! TCP forwarding from the host network to services inside Android.

use crate::{android, proc};
use std::io;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Serve `port` forever, trying `targets` (container ports) in order.
pub fn spawn(port: u16, targets: Vec<u16>, what: &'static str) {
    std::thread::spawn(move || {
        let mut warned = false;
        let listener = loop {
            match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
                Ok(l) => break l,
                Err(e) => {
                    if !warned {
                        warn!("{what}: cannot listen on port {port} ({e}); retrying. Is it used by another add-on?");
                        warned = true;
                    }
                    if !proc::sleep(proc::secs(10)) {
                        return;
                    }
                }
            }
        };
        info!("{what} available on port {port}");
        for client in listener.incoming().flatten() {
            let targets = targets.clone();
            // Refused connections simply close, as if the port were shut.
            let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
                if let Ok(server) = connect(&targets) {
                    relay(client, server);
                }
            });
        }
    });
}

fn connect(ports: &[u16]) -> io::Result<TcpStream> {
    let pid = android::init_pid().ok_or(io::ErrorKind::NotConnected)?;
    // The app may listen on the bridge address or only on Android's loopback.
    if let Some(ip) = container_ip(pid) {
        for p in ports {
            if let Ok(s) = TcpStream::connect_timeout(&SocketAddr::from((ip, *p)), CONNECT_TIMEOUT) {
                return Ok(s);
            }
        }
    }
    let ports = ports.to_vec();
    // setns() is per thread, so enter Android's network from a throwaway one.
    std::thread::spawn(move || {
        let ns = std::fs::File::open(format!("/proc/{pid}/ns/net"))?;
        if unsafe { libc::setns(ns.as_raw_fd(), libc::CLONE_NEWNET) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut last = io::Error::from(io::ErrorKind::ConnectionRefused);
        for p in ports {
            match TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, p).into(), CONNECT_TIMEOUT) {
                Ok(s) => return Ok(s),
                Err(e) => last = e,
            }
        }
        Err(last)
    })
    .join()
    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))
}

/// Read the address from the kernel's own table for that namespace.
fn container_ip(pid: i32) -> Option<Ipv4Addr> {
    parse_fib(&std::fs::read_to_string(format!("/proc/{pid}/net/fib_trie")).ok()?)
}

fn parse_fib(fib: &str) -> Option<Ipv4Addr> {
    let mut last = None;
    for line in fib.lines() {
        if let Some(ip) = line.trim().strip_prefix("|-- ") {
            last = ip.parse().ok();
        } else if line.contains("/32 host LOCAL") {
            if let Some(ip) = last.filter(|ip: &Ipv4Addr| !ip.is_loopback()) {
                return Some(ip);
            }
        }
    }
    None
}

fn relay(client: TcpStream, server: TcpStream) {
    for s in [&client, &server] {
        let _ = s.set_nodelay(true);
        keepalive(s);
    }
    let (Ok(c2), Ok(s2)) = (client.try_clone(), server.try_clone()) else { return };
    let upstream = std::thread::spawn(move || pump(c2, s2));
    pump(server, client);
    let _ = upstream.join();
}

/// io::copy uses splice(2) between sockets on Linux: no userspace copies.
fn pump(mut from: TcpStream, mut to: TcpStream) {
    if io::copy(&mut from, &mut to).is_err() {
        // Broken, not a clean half-close: tear down both directions.
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    } else {
        let _ = to.shutdown(Shutdown::Write);
    }
}

/// Detect peers that vanished (Wi-Fi drop, power cut) in about a minute.
fn keepalive(s: &TcpStream) {
    let opts = [
        (libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1),
        (libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 30),
        (libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 10),
        (libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3),
    ];
    for (level, name, value) in opts {
        let v: libc::c_int = value;
        unsafe {
            libc::setsockopt(s.as_raw_fd(), level, name, (&raw const v).cast(), std::mem::size_of_val(&v) as _)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn finds_container_address() {
        let fib = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 127.0.0.1\n        /32 host LOCAL\n     |-- 192.168.240.0\n        /24 link UNICAST\n     |-- 192.168.240.112\n        /32 host LOCAL\n     |-- 192.168.240.255\n        /32 link BROADCAST\n";
        assert_eq!(parse_fib(fib), Some(Ipv4Addr::new(192, 168, 240, 112)));
        assert_eq!(parse_fib(""), None);
    }

    #[test]
    fn relays_both_ways_and_half_closes() {
        let echo = TcpListener::bind("127.0.0.1:0").unwrap();
        let front = TcpListener::bind("127.0.0.1:0").unwrap();
        let (ea, fa) = (echo.local_addr().unwrap(), front.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = echo.accept().unwrap();
            let mut b = Vec::new();
            s.read_to_end(&mut b).unwrap();
            s.write_all(&b).unwrap();
        });
        std::thread::spawn(move || relay(front.accept().unwrap().0, TcpStream::connect(ea).unwrap()));
        let mut c = TcpStream::connect(fa).unwrap();
        let data = vec![7u8; 300_000];
        c.write_all(&data).unwrap();
        c.shutdown(Shutdown::Write).unwrap();
        let mut back = Vec::new();
        c.read_to_end(&mut back).unwrap();
        assert_eq!(back, data);
    }
}
