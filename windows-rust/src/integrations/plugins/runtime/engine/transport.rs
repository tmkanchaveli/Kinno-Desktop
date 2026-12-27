//! A script can only read its reviewed origin. Validate the actual addresses
//! handed to the connector, using the same resolution as the TLS transport.
use super::*;
use std::{io::Read, net::IpAddr};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};

const SINGLE: usize = 512 * 1024;
const TOTAL: usize = 1024 * 1024;
const CALLS: usize = 8;
const MAX_TIME: Duration = Duration::from_secs(3);

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_link_local()
                || v.is_loopback()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..=127).contains(&b))
                || (a == 192 && matches!((b, c), (0, 0) | (88, 99)))
                || (a == 198 && matches!(b, 18 | 19)))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && a != 0x2002
                && a & 0xfff0 != 0x3ff0
        }
    }
}

#[derive(Debug)]
struct SafeResolver {
    fixture: bool,
}
impl Resolver for SafeResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> std::result::Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if addresses.is_empty()
            || !addresses.iter().all(|v| {
                if self.fixture {
                    v.ip() == std::net::Ipv4Addr::LOCALHOST
                } else {
                    public(v.ip())
                }
            })
        {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addresses)
    }
}

fn target(origin: &str, raw: &str, fixture: bool) -> Option<Url> {
    let url = address(raw, fixture)?;
    (url.origin().ascii_serialization() == origin).then_some(url)
}

pub(in crate::integrations::plugins::runtime) fn media(origin: &str, raw: &str) -> Option<Url> {
    if cfg!(test) || net::isolated() {
        target(origin, raw, true)
    } else {
        address(raw, false)
    }
}

fn address(raw: &str, fixture: bool) -> Option<Url> {
    if raw.contains('\\') || raw.trim() != raw {
        return None;
    }
    let url = net::endpoint(raw).ok()?;
    if fixture {
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port().is_none_or(|v| v < 1024)
        {
            return None;
        }
    } else {
        let name = url.domain()?;
        if url.scheme() != "https"
            || !name.contains('.')
            || name.ends_with('.')
            || name.split('.').any(str::is_empty)
            || matches!(
                name.rsplit('.').next()?,
                "localhost"
                    | "local"
                    | "internal"
                    | "lan"
                    | "home"
                    | "arpa"
                    | "onion"
                    | "test"
                    | "invalid"
                    | "example"
            )
        {
            return None;
        }
    }
    Some(url)
}

pub(super) struct Network {
    origin: String,
    timeout: Duration,
    agent: std::cell::OnceCell<ureq::Agent>,
    count: Cell<usize>,
    bytes: Cell<usize>,
}
impl Network {
    pub(super) fn new(inv: &Invocation, agent: &ureq::Agent) -> Option<Self> {
        if inv.layout || !inv.network || inv.origin.is_empty() {
            return None;
        }
        let timeout = agent
            .config()
            .timeouts()
            .global
            .unwrap_or(MAX_TIME)
            .min(MAX_TIME);
        Some(Self {
            origin: inv.origin.clone(),
            timeout,
            agent: Default::default(),
            count: Cell::new(0),
            bytes: Cell::new(TOTAL),
        })
    }
    pub(super) fn read(&self, limit: &Limits, request: &str) -> Option<String> {
        if request.len() > 8197 || self.count.get() >= CALLS || limit.stopped() {
            return None;
        }
        self.count.set(self.count.get() + 1);
        let (method, raw) = request.split_once('\n')?;
        let fixture = cfg!(test) || net::isolated();
        let url = target(&self.origin, raw, fixture)?;
        if !matches!(method, "GET" | "HEAD") {
            return None;
        }
        // Never reuse a caller's proxy, middleware, connection or header state.
        let client = self.agent.get_or_init(|| {
            let config = ureq::Agent::config_builder()
                .proxy(None)
                .https_only(!fixture)
                .max_redirects(0)
                .max_idle_connections(0)
                .max_idle_connections_per_host(0)
                .http_status_as_error(false)
                .max_response_header_size(32 * 1024)
                .timeout_connect(Some(self.timeout))
                .timeout_resolve(Some(self.timeout))
                .user_agent(crate::net::USER_AGENT)
                .build();
            ureq::Agent::with_parts(
                config,
                DefaultConnector::default(),
                SafeResolver { fixture },
            )
        });
        let timeout = limit
            .deadline
            .checked_duration_since(Instant::now())?
            .min(self.timeout);
        if timeout.is_zero() || limit.stopped() {
            return None;
        }
        let req = if method == "GET" {
            client.get(url.as_str())
        } else {
            client.head(url.as_str())
        };
        let mut response = req
            .config()
            .timeout_global(Some(timeout))
            .build()
            .call()
            .ok()?;
        let status = response.status().as_u16();
        if limit.stopped() || !(200..=599).contains(&status) || (300..400).contains(&status) {
            return None;
        }
        let mut bytes = Vec::new();
        if method == "GET" {
            let max = self.bytes.get().min(SINGLE);
            if max == 0
                || response.headers().get("content-length").is_some_and(|n| {
                    n.to_str()
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                        .is_none_or(|v| v > max)
                })
            {
                return None;
            }
            let mut reader = response.body_mut().as_reader();
            let mut buf = [0u8; 8192];
            loop {
                if limit.stopped() {
                    return None;
                }
                let n = reader.read(&mut buf).ok()?;
                if n == 0 {
                    break;
                }
                if bytes.len() + n > max {
                    return None;
                }
                bytes.extend_from_slice(&buf[..n]);
                self.bytes.set(self.bytes.get() - n);
            }
        }
        let text = String::from_utf8(bytes).ok()?;
        Some(format!("{status}\n{text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_policy_checks_the_connected_address_and_exact_origin() {
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "198.18.0.1",
            "100.64.0.1",
            "10.0.0.5",
            "192.168.1.1",
            "192.0.0.2",
            "172.31.0.1",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fd00::1",
            "2001:db8::1",
            "2002::1234",
            "64:ff9b::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}")
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public(ip.parse().unwrap()))
        }
        let origin = "http://127.0.0.1:44555";
        assert!(target(origin, &format!("{origin}/path"), true).is_some());
        for raw in [
            "http://127.0.0.1:44556/path",
            "http://localhost:44555/path",
            "http://user@127.0.0.1:44555/x",
            "http://127.0.0.1:44555/#x",
            "file:///C:/test",
            "https://example.invalid/",
        ] {
            assert!(target(origin, raw, true).is_none())
        }
    }
}
