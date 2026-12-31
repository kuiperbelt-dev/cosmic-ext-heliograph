//! `cosmic-ext-heliograph daemon`: the core and its D-Bus API, until a signal ends it.

use crate::paths;
use heliograph_core::clipboard::WaylandClipboard;
use heliograph_core::{Config, Core, NetConfig, dbus};
use std::fs::{File, TryLockError};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the command line can change. Without options the daemon uses the protocol's ports on
/// every interface and the folders of the current user.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub state_dir: Option<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub name: Option<String>,
    /// Bind to this address only, on free ports, announcing nothing: for demos and tests.
    pub bind_only: Option<IpAddr>,
    /// The discovery port with `--bind-only`; free port when absent.
    pub udp_port: Option<u16>,
    /// Do nothing while no phone is paired: how the login starts it.
    pub if_paired: bool,
}

pub const USAGE: &str = "usage: cosmic-ext-heliograph daemon [--state-dir DIR] [--download-dir DIR] [--name NAME] [--if-paired] [--bind-only ADDRESS [--udp-port PORT]]";

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs {what}"))
        };
        match a.as_str() {
            "--state-dir" => o.state_dir = Some(value("a folder")?.into()),
            "--download-dir" => o.download_dir = Some(value("a folder")?.into()),
            "--name" => o.name = Some(value("a name")?),
            "--if-paired" => o.if_paired = true,
            "--bind-only" => {
                let v = value("an address")?;
                o.bind_only = Some(v.parse().map_err(|_| format!("{v} is not an address"))?);
            }
            "--udp-port" => {
                let v = value("a port")?;
                o.udp_port = Some(v.parse().map_err(|_| format!("{v} is not a port"))?);
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(o)
}

pub fn config(o: &Options) -> Config {
    let net = match o.bind_only {
        Some(ip) => NetConfig {
            bind: ip,
            udp_port: o.udp_port.unwrap_or(0),
            ..NetConfig::loopback()
        },
        None => NetConfig::lan(),
    };
    let mut config = Config::new(
        o.state_dir.clone().unwrap_or_else(paths::state_dir),
        o.download_dir.clone().unwrap_or_else(paths::download_dir),
        o.name.as_deref().unwrap_or(&paths::computer_name()),
        net,
    );
    config.pictures_dir = paths::pictures_dir();
    config.look_dir = paths::preview_dir();
    // A demo or test daemon keeps its mounts with its state, never in the person's run folder.
    if o.state_dir.is_none() && o.bind_only.is_none() {
        config.mount_dir = paths::mount_dir().unwrap_or(config.mount_dir);
    }
    config.clipboard = Some(Arc::new(WaylandClipboard::new()));
    config
}

/// Holds every daemon started with it in its environment to one address, as `--bind-only` does.
/// The window and the panel icon pass their environment to the daemon they start, so a demo that
/// sets it starts nothing that listens on the network.
pub const BIND_ONLY_ENV: &str = "HELIOGRAPH_BIND_ONLY";

/// `o` held to the address in `held`. An address that cannot be read is an error: the daemon
/// does not start on the network instead.
fn hold(mut o: Options, held: Option<std::ffi::OsString>) -> Result<Options, String> {
    if let Some(held) = held {
        let address = held.to_str().and_then(|h| h.parse().ok());
        o.bind_only = Some(address.ok_or_else(|| format!("{BIND_ONLY_ENV} is not an address"))?);
    }
    Ok(o)
}

/// Whether a phone was paired with this computer and not unpaired since.
fn has_phone(state_dir: &Path) -> bool {
    std::fs::read_dir(state_dir.join("trusted")).is_ok_and(|mut d| {
        d.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "json")))
    })
}

/// Locks the state folder for this daemon.
fn only_daemon(state_dir: &Path) -> Result<File, String> {
    std::fs::create_dir_all(state_dir)
        .and_then(|()| File::create(state_dir.join("daemon.lock")))
        .map_err(TryLockError::Error)
        .and_then(|f| f.try_lock().map(|()| f))
        .map_err(|e| format!("could not start (is another daemon running?): {e}"))
}

pub fn run(o: Options) -> Result<(), String> {
    let o = hold(o, std::env::var_os(BIND_ONLY_ENV))?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let config = config(&o);
    if o.if_paired && !has_phone(&config.state_dir) {
        return Ok(());
    }
    // Held until the daemon ends: a second one stops here, before it writes or sends anything.
    let _lock = only_daemon(&config.state_dir)?;
    let clipboard = config.clipboard.clone();
    rt.block_on(async {
        let core = Core::start(config)
            .await
            .map_err(|e| format!("could not start: {e}"))?;
        let conn = dbus::serve(core.clone(), None).await.map_err(|e| {
            format!("could not take the D-Bus name (is another daemon running?): {e}")
        })?;
        crate::fl::init();
        tokio::spawn(crate::notify::run(core.clone(), conn, clipboard));
        cosmic_ext_log::info!(
            "ready",
            "The daemon is ready, version {}",
            env!("CARGO_PKG_VERSION")
        );
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| e.to_string())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        core.shutdown();
        cosmic_ext_log::info!("stopped", "The daemon has stopped");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn options_parse() {
        let o = parse(&a(&[
            "--state-dir",
            "/x",
            "--bind-only",
            "127.0.0.1",
            "--name",
            "Demo",
        ]))
        .unwrap();
        assert_eq!(o.state_dir, Some("/x".into()));
        assert_eq!(o.bind_only, Some("127.0.0.1".parse().unwrap()));
        assert_eq!(o.name.as_deref(), Some("Demo"));
        assert!(parse(&a(&["--bind-only", "phone.local"])).is_err());
        assert!(parse(&a(&["--state-dir"])).is_err());
        assert!(parse(&a(&["--wat"])).is_err());
    }

    #[test]
    fn bind_only_means_free_ports_and_no_announcements() {
        let c = config(&Options {
            bind_only: Some("127.0.0.1".parse().unwrap()),
            ..Options::default()
        });
        assert!(c.net.announce_to.is_empty());
        assert_eq!(c.net.bind, "127.0.0.1".parse::<IpAddr>().unwrap());
        assert_eq!(c.net.udp_port, 0);
    }

    #[test]
    fn the_default_listens_on_the_protocol_ports() {
        let c = config(&Options::default());
        assert_eq!(
            (
                c.net.udp_port,
                *c.net.tcp_ports.start(),
                *c.net.tcp_ports.end()
            ),
            (1716, 1716, 1764)
        );
        assert_eq!(c.net.announce_to.len(), 1);
    }
}
