//! Connecting to paired devices from this side: the last address, then mDNS, then a sweep of the
//! local subnets. The last address and the sweep only on networks the device was connected on. A device that connects to us is served by the listener as before; either way it
//! has one link.

use crate::core::{Core, Reconnect};
use crate::find::{self, Found, Network};
use crate::packet::{self, IdentityInfo};
use crate::tls::Pin;
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant, SystemTime};

const SWEEP_EVERY: Duration = Duration::from_secs(180);
/// A wait that took this much longer than asked, by the wall clock, means the computer slept.
const SLEPT: Duration = Duration::from_secs(30);

impl Core {
    /// The paired devices without a link.
    fn away(&self) -> Vec<String> {
        let st = self.lock();
        let mut v: Vec<String> = st
            .devices
            .iter()
            .filter(|(id, d)| d.link.is_none() && self.inner.trust.get(id).is_some())
            .map(|(id, _)| id.clone())
            .collect();
        v.sort();
        v
    }

    /// Connections from before the computer slept may be dead without knowing it.
    fn drop_links(&self) {
        let links: Vec<(String, u64)> = self
            .lock()
            .devices
            .iter()
            .filter(|(id, _)| self.inner.trust.get(id).is_some())
            .filter_map(|(id, d)| Some((id.clone(), d.link.as_ref()?.conn)))
            .collect();
        for (id, conn) in links {
            self.unregister_link(&id, conn);
        }
    }

    pub(crate) async fn dial_loop(self, how: Reconnect) {
        let mut swept: Option<Instant> = None;
        let mut ports_tried: HashMap<String, Instant> = HashMap::new();
        loop {
            tokio::select! {
                () = self.dial_round(how, &mut swept, &mut ports_tried) => {}
                () = self.stopped() => return,
            }
            let asleep = SystemTime::now();
            tokio::select! {
                () = tokio::time::sleep(how.every) => {}
                () = self.stopped() => return,
            }
            if asleep.elapsed().is_ok_and(|t| t > how.every + SLEPT) {
                self.drop_links();
                swept = None;
                ports_tried.clear();
            }
        }
    }

    async fn dial_round(
        &self,
        how: Reconnect,
        swept: &mut Option<Instant>,
        ports_tried: &mut HashMap<String, Instant>,
    ) {
        let mut away = self.away();
        // A device that was connected meanwhile is looked for on all ports again.
        ports_tried.retain(|id, _| away.contains(id));
        if away.is_empty() {
            return;
        }
        let networks = self.networks().await;
        let mut i = 0;
        while i < away.len() {
            let last = self.inner.trust.get(&away[i]).and_then(|t| t.address);
            match last {
                Some(a) if self.dial_ports(&away[i], a, &networks, ports_tried).await => {
                    away.remove(i);
                }
                _ => i += 1,
            }
        }
        if !how.search || away.is_empty() {
            return;
        }
        self.dial_found(&mut away, find::mdns().await, &networks)
            .await;
        if !away.is_empty() && swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
            let known: Vec<String> = away
                .iter()
                .filter_map(|id| self.inner.trust.get(id))
                .flat_map(|t| t.networks)
                .collect();
            let targets = find::sweep_targets(&networks, &known);
            if targets.is_empty() {
                return;
            }
            *swept = Some(Instant::now());
            let found = find::sweep(targets)
                .await
                .into_iter()
                .map(|addr| Found { addr, id: None })
                .collect();
            self.dial_found(&mut away, found, &networks).await;
        }
    }

    /// The subnets this computer is on now.
    pub(crate) async fn networks(&self) -> Vec<Network> {
        match &self.inner.cfg.net.networks {
            Some(fixed) => fixed.clone(),
            None => find::system_networks().await,
        }
    }

    async fn dial_found(&self, away: &mut Vec<String>, found: Vec<Found>, networks: &[Network]) {
        for Found { addr, id } in found {
            // A device that is connected is not the one being looked for.
            let taken = self
                .lock()
                .devices
                .values()
                .any(|d| d.link.as_ref().is_some_and(|l| l.remote == addr.ip()));
            if taken {
                continue;
            }
            let mut i = 0;
            while i < away.len() {
                // A service that announces the device's own id is not a probe of a stranger.
                let announced = id.as_ref() == Some(&away[i]);
                let on = (!announced).then_some(networks);
                if self.dial(&away[i], addr, on).await.is_ok() {
                    away.remove(i);
                    break;
                }
                i += 1;
            }
        }
    }

    /// Dials `addr`, trying the app's other ports when nothing listens on that one: all of them
    /// every `SWEEP_EVERY`, the first one otherwise.
    async fn dial_ports(
        &self,
        id: &str,
        addr: SocketAddr,
        networks: &[Network],
        ports_tried: &mut HashMap<String, Instant>,
    ) -> bool {
        let refused = |r: &io::Result<()>| {
            r.as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
        };
        let first = self.dial(id, addr, Some(networks)).await;
        if !refused(&first) || !find::PORTS.contains(&addr.port()) {
            return first.is_ok();
        }
        let all = ports_tried
            .get(id)
            .is_none_or(|at| at.elapsed() >= SWEEP_EVERY);
        if all {
            ports_tried.insert(id.to_string(), Instant::now());
        }
        let ports = find::PORTS.take(if all { usize::MAX } else { 1 });
        for port in ports.filter(|p| *p != addr.port()) {
            let next = self
                .dial(id, SocketAddr::new(addr.ip(), port), Some(networks))
                .await;
            if !refused(&next) {
                return next.is_ok();
            }
        }
        false
    }

    /// Connects to the paired device `id` at `addr`; only its own certificate is accepted.
    /// `Ok` also when it needs no connection from us. Nothing is sent on a network of `networks`
    /// that the device was not connected on before; `None` when it announced itself at `addr`.
    async fn dial(
        &self,
        id: &str,
        addr: SocketAddr,
        networks: Option<&[Network]>,
    ) -> io::Result<()> {
        if !crate::net::local_network(addr.ip()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let Some(trusted) = self.inner.trust.get(id) else {
            return Ok(());
        };
        let Some(cert) = trusted.cert_der() else {
            return Ok(());
        };
        if networks.is_some_and(|n| !find::may_dial(n, &trusted.networks, addr.ip())) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let at = (id.to_string(), addr);
        {
            let mut st = self.lock();
            let linked = st.devices.get(id).is_some_and(|d| d.link.is_some());
            if linked || !st.connecting.insert(at.clone()) {
                return Ok(());
            }
        }
        let info = IdentityInfo {
            device_id: id.to_string(),
            name: trusted.name,
            device_type: trusted.device_type,
            protocol_version: packet::PROTOCOL_VERSION,
            tcp_port: Some(addr.port()),
            incoming: vec![],
            outgoing: vec![],
        };
        let opened = self.open_out(&info, addr.ip(), Some(Pin::Cert(cert))).await;
        self.lock().connecting.remove(&at);
        let (tls, cert) = opened?;
        // The device may have connected to us meanwhile, or been unpaired.
        let wanted = self.inner.trust.get(id).is_some()
            && self
                .lock()
                .devices
                .get(id)
                .is_some_and(|d| d.link.is_none());
        if wanted {
            let core = self.clone();
            tokio::spawn(async move {
                if let Err(e) = core.run_link(tls, cert, info, addr.ip(), false, None).await {
                    cosmic_ext_log::debug!(
                        "connection-ended",
                        "A connection to a phone ended: {e}"
                    );
                }
            });
        }
        Ok(())
    }
}
