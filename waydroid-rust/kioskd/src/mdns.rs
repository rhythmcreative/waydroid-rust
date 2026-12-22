//! Advertise the app's ESPHome API on the LAN. Android's own announcement
//! never leaves the container's NAT.

use crate::{android::LXC_CONFIG, config::Options, proc};
use anyhow::Result;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::net::{IpAddr, UdpSocket};

const SERVICE: &str = "_esphomelib._tcp.local.";

/// Source address the kernel would use for the default route.
fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:53").ok()?; // UDP connect sends nothing
    Some(s.local_addr().ok()?.ip())
}

/// Home Assistant aborts discovery without a `mac` record.
fn container_mac(lxc_config: &str) -> Option<String> {
    let line = lxc_config.lines().find(|l| l.starts_with("lxc.net.0.hwaddr"))?;
    let mac: String = line.split('=').nth(1)?.chars().filter(char::is_ascii_hexdigit).collect();
    (mac.len() == 12).then(|| mac.to_lowercase())
}

/// DNS labels are limited to 63 bytes.
fn instance_name(raw: &str) -> String {
    let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    while name.len() > 63 {
        name.pop();
    }
    if name.is_empty() { "waydroid".into() } else { name }
}

fn publish(o: &Options, ip: IpAddr) -> Result<ServiceDaemon> {
    let name = instance_name(&o.esphome_node_name);
    let mac = std::fs::read_to_string(LXC_CONFIG).ok().and_then(|c| container_mac(&c));
    let mac = mac.unwrap_or_else(|| "00163ef9d303".into());
    let txt = [
        ("mac", mac.as_str()),
        ("friendly_name", name.as_str()),
        ("version", "2026.10.0"),
        ("platform", "ESP32"),
        ("board", "kiosk-satellite"),
        ("network", "wifi"),
        ("project_name", "kiosk_satellite.bluetooth_proxy"),
        ("project_version", env!("CARGO_PKG_VERSION")),
    ];
    let host = format!("{}.local.", name.replace(' ', "-"));
    let service = ServiceInfo::new(SERVICE, &name, &host, ip, o.esphome_api_port, &txt[..])?;
    let daemon = ServiceDaemon::new()?;
    // Only the LAN: not docker0, hassio or the Waydroid bridge.
    daemon.disable_interface(IfKind::All)?;
    daemon.enable_interface(IfKind::Addr(ip))?;
    daemon.register(service)?;
    info!("Announcing '{name}' to Home Assistant on {ip}:{}", o.esphome_api_port);
    Ok(daemon)
}

/// Keep the announcement in step with the host's address (DHCP, late Wi-Fi).
pub fn spawn(o: Options) {
    if !o.esphome_advertise || o.esphome_api_port == 0 {
        return;
    }
    std::thread::spawn(move || {
        let mut current: Option<(IpAddr, ServiceDaemon)> = None;
        loop {
            let ip = lan_ip();
            if ip.is_some() && ip != current.as_ref().map(|c| c.0) {
                if let Some((_, old)) = current.take() {
                    let _ = old.shutdown();
                }
                match publish(&o, ip.unwrap()) {
                    Ok(d) => current = Some((ip.unwrap(), d)),
                    Err(e) => warn!("mDNS: {e:#}"),
                }
            }
            if !proc::sleep(proc::secs(30)) {
                break;
            }
        }
        if let Some((_, d)) = current {
            let _ = d.shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac() {
        assert_eq!(container_mac("a = b\nlxc.net.0.hwaddr = 00:16:3E:f9:d3:03\n").unwrap(), "00163ef9d303");
        assert_eq!(container_mac("nothing"), None);
    }

    #[test]
    fn sanitises_names() {
        assert_eq!(instance_name("  my   kiosk "), "my kiosk");
        assert_eq!(instance_name(""), "waydroid");
        assert!(instance_name(&"ñ".repeat(60)).len() <= 63);
    }
}
