//! Relay server: forwards encrypted envelopes, never sees plaintext.

use anyhow::{Context, bail};
use termchat_relay::{Config, Limits, serve_with_metrics};

const USAGE: &str = "usage: termchat-relay [--listen 127.0.0.1:8080] [--onion-listen 127.0.0.1:8081] [--metrics-listen 127.0.0.1:9464] [--trust-proxy] [--trust-proxy-from 172.30.53.2] [--reports termchat-reports.log] [--db termchat-relay.db] [--max-queue-gib 10] [--puzzle-effort 6]";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    // The database, its WAL and the report journal must not be readable by others.
    #[cfg(unix)]
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));

    let mut listen = "127.0.0.1:8080".to_string();
    let mut onion_listen = None;
    let mut metrics_listen = None;
    let mut trust_proxy = false;
    let mut trusted_proxies = Vec::new();
    let mut reports = "termchat-reports.log".to_string();
    let mut db = "termchat-relay.db".to_string();
    let mut limits = Limits::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => listen = args.next().context(USAGE)?,
            // Signed logins named the host; queues need no login (ADR-023).
            // Still accepted so existing service files keep working.
            "--host" => {
                args.next().context(USAGE)?;
                tracing::warn!("--host is no longer used and can be removed");
            }
            "--onion-listen" => onion_listen = Some(args.next().context(USAGE)?),
            "--metrics-listen" => {
                metrics_listen = Some(metrics_addr(&args.next().context(USAGE)?)?)
            }
            "--trust-proxy" => trust_proxy = true,
            // ADR-063 amendment 1: a proxy on another address, named exactly.
            "--trust-proxy-from" => {
                let ip: std::net::IpAddr = args
                    .next()
                    .context(USAGE)?
                    .parse()
                    .context("--trust-proxy-from takes one IP address, like 172.30.53.2")?;
                trust_proxy = true;
                trusted_proxies.push(ip);
            }
            "--reports" => reports = args.next().context(USAGE)?,
            "--db" => db = args.next().context(USAGE)?,
            // ADR-055 A: all queues together; the operator knows their disk.
            "--max-queue-gib" => {
                let gib: u64 = args.next().context(USAGE)?.parse().context(USAGE)?;
                if !(1..=1024).contains(&gib) {
                    bail!("--max-queue-gib takes 1 to 1024");
                }
                limits.max_queue_bytes = gib << 30;
            }
            // ADR-056: Equi-X solutions per queue over Tor past its budget.
            "--puzzle-effort" => {
                let n: u8 = args.next().context(USAGE)?.parse().context(USAGE)?;
                if !(1..=termchat_proto::MAX_PUZZLE_EFFORT).contains(&n) {
                    bail!("--puzzle-effort takes 1 to 16");
                }
                limits.puzzle_effort = n;
            }
            _ => bail!(USAGE),
        }
    }

    // Security audit 2026-12-08, S4: umask covers new files, not a folder
    // the operator chose; say so if others can read where the database lives.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = std::path::Path::new(&db);
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => std::path::Path::new("."),
        };
        for p in [dir, path] {
            if std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
                tracing::warn!("others can read {}; chmod go-rwx it", p.display());
            }
        }
    }
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    let onion = match &onion_listen {
        Some(addr) => Some(tokio::net::TcpListener::bind(addr).await?),
        None => None,
    };
    let metrics = match metrics_listen {
        Some(addr) => Some(tokio::net::TcpListener::bind(addr).await?),
        None => None,
    };
    tracing::info!("listening on {listen} (onion: {onion_listen:?}, metrics: {metrics_listen:?})");
    serve_with_metrics(
        listener,
        onion,
        metrics,
        Config {
            trust_proxy,
            trusted_proxies,
            db: Some(db.into()),
            reports: Some(reports.into()),
            limits,
        },
    )
    .await?;
    Ok(())
}

/// ADR-052: metrics only on loopback; no flag overrides this.
fn metrics_addr(arg: &str) -> anyhow::Result<std::net::SocketAddr> {
    let addr: std::net::SocketAddr = arg
        .parse()
        .context("--metrics-listen takes an IP address and port, like 127.0.0.1:9464")?;
    if !addr.ip().is_loopback() {
        bail!("--metrics-listen must be a loopback address (127.0.0.1 or [::1]), not {addr}");
    }
    Ok(addr)
}

#[cfg(test)]
mod tests {
    #[test]
    fn metrics_only_on_loopback() {
        assert!(super::metrics_addr("127.0.0.1:9464").is_ok());
        assert!(super::metrics_addr("[::1]:9464").is_ok());
        assert!(super::metrics_addr("0.0.0.0:9464").is_err());
        assert!(super::metrics_addr("10.0.0.1:9464").is_err());
        assert!(super::metrics_addr("[::]:9464").is_err());
        assert!(super::metrics_addr("localhost:9464").is_err());
    }
}
