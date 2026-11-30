//! Finding the server on the home network: LAN addresses, mDNS and the
//! pairing link shown as a QR code.

use std::net::IpAddr;

use mdns_sd::{ServiceDaemon, ServiceInfo};

/// The mDNS service type clients browse for.
pub const SERVICE_TYPE: &str = "_kaizen._tcp.local.";

/// Addresses other devices can reach: IPv4 first, no loopback or link-local.
pub fn lan_addresses() -> Vec<IpAddr> {
    let mut addrs: Vec<IpAddr> = local_ip_address::list_afinet_netifas()
        .unwrap_or_default()
        .into_iter()
        .map(|(_, ip)| ip)
        .filter(|ip| match ip {
            IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified(),
            IpAddr::V6(v6) => {
                !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80
            }
        })
        .collect();
    addrs.sort_by_key(|ip| (ip.is_ipv6(), *ip));
    addrs.dedup();
    addrs
}

pub fn server_url(ip: IpAddr, port: u16, tls: bool) -> String {
    let scheme = if tls { "https" } else { "http" };
    match ip {
        IpAddr::V4(v4) => format!("{scheme}://{v4}:{port}"),
        IpAddr::V6(v6) => format!("{scheme}://[{v6}]:{port}"),
    }
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The link a phone opens from the QR code.
/// `fingerprint` is the pinned certificate's SHA-256 for self-signed TLS.
pub fn pair_link(server_url: &str, code: &str, name: &str, fingerprint: Option<&str>) -> String {
    let mut link = format!(
        "kaizen://pair?server={}&code={}&name={}",
        percent_encode(server_url),
        percent_encode(code),
        percent_encode(name)
    );
    if let Some(fp) = fingerprint {
        link.push_str("&fp=");
        link.push_str(fp);
    }
    link
}

/// A QR code for the terminal.
pub fn qr_for_terminal(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::unicode::Dense1x2>()
            .dark_color(qrcode::render::unicode::Dense1x2::Light)
            .light_color(qrcode::render::unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}

/// Keeps the mDNS announcement alive while held.
pub struct Advertisement {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// Announces `_kaizen._tcp` on every interface so apps can find the server
/// without typing an address.
pub fn advertise(
    name: &str,
    port: u16,
    server_id: &str,
    tls: bool,
) -> Result<Advertisement, String> {
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    let host = hostname();
    let props = [
        ("id", server_id),
        ("api", "v1"),
        ("version", env!("CARGO_PKG_VERSION")),
        ("path", "/v1"),
        ("tls", if tls { "1" } else { "0" }),
    ];
    let info = ServiceInfo::new(
        SERVICE_TYPE,
        name,
        &format!("{host}.local."),
        (),
        port,
        &props[..],
    )
    .map_err(|e| e.to_string())?
    .enable_addr_auto();
    let fullname = info.get_fullname().to_owned();
    daemon.register(info).map_err(|e| e.to_string())?;
    Ok(Advertisement { daemon, fullname })
}

pub fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "kaizen".into())
        .split('.')
        .next()
        .unwrap_or("kaizen")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_link_is_url_safe() {
        let link = pair_link(
            "http://192.168.1.10:8420",
            "ABCD-EFGH-JKMN",
            "Kaizen at home",
            None,
        );
        assert_eq!(
            link,
            "kaizen://pair?server=http%3A%2F%2F192.168.1.10%3A8420&code=ABCD-EFGH-JKMN&name=Kaizen%20at%20home"
        );
        assert!(qr_for_terminal(&link).is_some_and(|q| q.contains('█')));
        let pinned = pair_link("https://pi:8420", "C", "K", Some("ab12"));
        assert!(pinned.ends_with("&name=K&fp=ab12"));
    }

    #[test]
    fn ipv6_urls_are_bracketed() {
        assert_eq!(
            server_url("fd00::5".parse().unwrap(), 8420, false),
            "http://[fd00::5]:8420"
        );
        assert_eq!(
            server_url("10.0.0.2".parse().unwrap(), 8420, true),
            "https://10.0.0.2:8420"
        );
    }
}
