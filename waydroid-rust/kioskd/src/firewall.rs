//! iptables rules for the Waydroid bridge. The add-on uses the host network,
//! so rules are removed again on shutdown instead of being left on the host.

use crate::proc;

const RULES: &[(&str, &str, &str)] = &[
    ("filter", "FORWARD", "-i waydroid0 -j ACCEPT"),
    ("filter", "FORWARD", "-o waydroid0 -j ACCEPT"),
    ("nat", "POSTROUTING", "-s 192.168.240.0/24 ! -d 192.168.240.0/24 -j MASQUERADE"),
    ("nat", "PREROUTING", "-i waydroid0 -p udp --dport 53 -j DNAT --to-destination 1.1.1.1:53"),
    ("nat", "PREROUTING", "-i waydroid0 -p tcp --dport 53 -j DNAT --to-destination 1.1.1.1:53"),
];

fn iptables(table: &str, op: &str, chain: &str, rule: &str) -> anyhow::Result<String> {
    let mut argv = vec!["iptables", "-w", "5", "-t", table, op, chain];
    argv.extend(rule.split_whitespace());
    proc::run(&argv, proc::secs(10))
}

pub fn apply() {
    for (table, chain, rule) in RULES {
        if iptables(table, "-C", chain, rule).is_err() {
            if let Err(e) = iptables(table, "-I", chain, rule) {
                warn!("firewall: {e:#}");
            }
        }
    }
}

pub fn remove() {
    for (table, chain, rule) in RULES {
        // Bounded: also clears duplicates left behind by older versions.
        for _ in 0..10 {
            if iptables(table, "-D", chain, rule).is_err() {
                break;
            }
        }
    }
}
