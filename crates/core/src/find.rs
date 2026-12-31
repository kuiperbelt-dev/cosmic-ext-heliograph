//! Where a paired phone may be besides its last address: what mDNS reports, and every address of
//! the local subnets. All of it is outgoing traffic (mDNS goes through the system's Avahi daemon).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::task::JoinSet;

/// The ports the Android app's TCP server can be on; it takes the first free one.
pub(crate) const PORTS: std::ops::RangeInclusive<u16> = 1716..=1764;

/// The app drops a connection that follows another from the same address within a second.
pub(crate) const APP_PAUSE: Duration = Duration::from_millis(1500);

/// A `_kdeconnect._udp` service: where it is, and the device id it announces.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub(crate) addr: SocketAddr,
    pub(crate) id: Option<String>,
}

/// `_kdeconnect._udp` services Avahi knows of, IPv4 only.
pub(crate) async fn mdns() -> Vec<Found> {
    let out = tokio::time::timeout(
        Duration::from_secs(8),
        Command::new("avahi-browse")
            .args(["-rptk", "_kdeconnect._udp"])
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let Ok(Ok(out)) = out else {
        return vec![];
    };
    parse_avahi(&String::from_utf8_lossy(&out.stdout))
}

pub(crate) fn parse_avahi(text: &str) -> Vec<Found> {
    let mut v: Vec<Found> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(';').collect();
            if f.len() < 9 || f[0] != "=" || f[2] != "IPv4" {
                return None;
            }
            // The TXT record is the rest of the line: `"key=value" "key=value"`.
            let id = l
                .split_once("\"id=")
                .and_then(|(_, rest)| rest.split('"').next())
                .map(str::to_string);
            Some(Found {
                addr: SocketAddr::new(f[7].parse().ok()?, f[8].parse().ok()?),
                id,
            })
        })
        .filter(|a| {
            PORTS.contains(&a.addr.port())
                && !a.addr.ip().is_loopback()
                && crate::net::local_network(a.addr.ip())
        })
        .collect();
    v.sort_by_key(|f| f.addr);
    v.dedup();
    v
}

/// A subnet this computer is on. `router` is the hardware address of its gateway, which tells two
/// networks with the same address range apart; a subnet without one cannot be recognized.
#[derive(Debug, Clone, PartialEq)]
pub struct Network {
    pub router: Option<String>,
    pub address: Ipv4Addr,
    pub prefix: u8,
}

impl Network {
    fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::MAX
            .checked_shl(32 - u32::from(self.prefix.min(32)))
            .unwrap_or(0);
        u32::from(ip) & mask == u32::from(self.address) & mask
    }

    fn known(&self, known: &[String]) -> bool {
        self.router.as_ref().is_some_and(|r| known.contains(r))
    }
}

/// The router of the network `ip` is reached through: its own subnet's, or for an address
/// beyond the subnets, the first router there is.
pub(crate) fn router_of(networks: &[Network], ip: IpAddr) -> Option<String> {
    let IpAddr::V4(ip) = ip else {
        return None;
    };
    match networks.iter().find(|n| n.contains(ip)) {
        Some(n) => n.router.clone(),
        None => networks.iter().find_map(|n| n.router.clone()),
    }
}

/// Whether a connection may be tried to `ip` for a device that was connected on the networks of
/// the `known` routers.
pub(crate) fn may_dial(networks: &[Network], known: &[String], ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    match networks.iter().find(|n| n.contains(ip)) {
        Some(n) => n.known(known),
        None => networks.iter().any(|n| n.known(known)),
    }
}

/// The addresses a sweep may probe: the hosts of the subnets whose router is known.
pub(crate) fn sweep_targets(networks: &[Network], known: &[String]) -> Vec<Ipv4Addr> {
    let mut all: Vec<Ipv4Addr> = networks
        .iter()
        .filter(|n| n.known(known))
        .flat_map(|n| hosts(n.address, n.prefix))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// The private IPv4 subnets of the wired and wireless interfaces. VPN, container and virtual
/// interfaces are left out.
pub(crate) async fn system_networks() -> Vec<Network> {
    let ip = |args: &'static [&'static str]| async move {
        let out = Command::new("ip").args(args).output().await.ok()?;
        serde_json::from_slice::<serde_json::Value>(&out.stdout).ok()
    };
    let (Some(addrs), routes, neighbors) = (
        ip(&["-j", "-4", "addr", "show", "up"]).await,
        ip(&["-j", "-4", "route", "show", "default"]).await,
        ip(&["-j", "-4", "neigh", "show"]).await,
    ) else {
        return vec![];
    };
    parse_networks(
        &addrs,
        &routes.unwrap_or_default(),
        &neighbors.unwrap_or_default(),
    )
}

fn parse_networks(
    addrs: &serde_json::Value,
    routes: &serde_json::Value,
    neighbors: &serde_json::Value,
) -> Vec<Network> {
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let router = |dev: &str| -> Option<String> {
        let gateway = list(routes)
            .into_iter()
            .find(|r| r["dev"] == dev && r["gateway"].is_string())?["gateway"]
            .clone();
        list(neighbors)
            .into_iter()
            .find(|n| n["dev"] == dev && n["dst"] == gateway)?["lladdr"]
            .as_str()
            .map(str::to_lowercase)
    };
    let mut v = vec![];
    for link in list(addrs) {
        let name = link["ifname"].as_str().unwrap_or("");
        if !["en", "eth", "wl"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        for a in list(&link["addr_info"]) {
            let (Some(ip), Some(len)) = (a["local"].as_str(), a["prefixlen"].as_u64()) else {
                continue;
            };
            if let Ok(address) = ip.parse::<Ipv4Addr>()
                && address.is_private()
            {
                v.push(Network {
                    router: router(name),
                    address,
                    prefix: len.min(32) as u8,
                });
            }
        }
    }
    v
}

/// The other hosts of `ip`'s subnet, at most the 254 of its /24.
pub(crate) fn hosts(ip: Ipv4Addr, prefix: u8) -> Vec<Ipv4Addr> {
    let prefix = prefix.clamp(24, 30);
    let mask = u32::MAX << (32 - prefix);
    let net = u32::from(ip) & mask;
    (net + 1..net + !mask)
        .map(Ipv4Addr::from)
        .filter(|h| *h != ip)
        .collect()
}

/// Which of `hosts` accept a connection on the first KDE Connect port.
pub(crate) async fn sweep(all: Vec<Ipv4Addr>) -> Vec<SocketAddr> {
    let mut open = vec![];
    if all.is_empty() {
        return open;
    }
    for chunk in all.chunks(64) {
        let mut set = JoinSet::new();
        for h in chunk {
            let addr = SocketAddr::new(IpAddr::V4(*h), *PORTS.start());
            set.spawn(async move {
                let c = tokio::time::timeout(Duration::from_millis(1500), TcpStream::connect(addr));
                matches!(c.await, Ok(Ok(_))).then_some(addr)
            });
        }
        while let Some(r) = set.join_next().await {
            open.extend(r.ok().flatten());
        }
    }
    open.sort();
    // Each probe counted as a connection to the app.
    tokio::time::sleep(APP_PAUSE).await;
    open
}

#[cfg(test)]
mod network_tests {
    use super::*;

    #[test]
    fn a_network_is_known_by_its_router_not_its_address_range() {
        let at = |router: &str| {
            vec![Network {
                router: Some(router.into()),
                address: Ipv4Addr::new(192, 168, 1, 10),
                prefix: 24,
            }]
        };
        let home = ["aa:aa:aa:aa:aa:aa".to_string()];
        let phone: IpAddr = "192.168.1.20".parse().unwrap();
        assert!(may_dial(&at("aa:aa:aa:aa:aa:aa"), &home, phone));
        assert_eq!(sweep_targets(&at("aa:aa:aa:aa:aa:aa"), &home).len(), 253);
        assert!(!may_dial(&at("bb:bb:bb:bb:bb:bb"), &home, phone));
        assert!(sweep_targets(&at("bb:bb:bb:bb:bb:bb"), &home).is_empty());
        assert!(sweep_targets(&at("aa:aa:aa:aa:aa:aa"), &[]).is_empty());
    }
}
