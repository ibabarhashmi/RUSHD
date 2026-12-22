//! Egress rules.  A worker may reach the internet, but not the loopback
//! interface, the private networks or the cloud metadata endpoints: those are
//! where the kernel's own secrets live.
//!
//! The rule is deny-by-default for internal addresses.  `EGRESS_ALLOW` adds
//! explicit exceptions (host or host suffix).

use crate::config::Settings;
use std::net::{IpAddr, Ipv4Addr};

/// Host names that always mean "this machine" or "the provider's metadata".
const BLOCKED_HOSTS: [&str; 5] = [
    "localhost",
    "localhost.localdomain",
    "metadata.google.internal",
    "metadata",
    "instance-data",
];

fn is_internal(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.octets()[0] >= 240 // reserved
                || v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]) // CGNAT
                || (v4.octets()[0] == 192 && v4.octets()[1] == 0 && v4.octets()[2] == 0) // protocol assignments
                || (v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19)) // benchmarking
                || v4 == &Ipv4Addr::new(169, 254, 169, 254) // metadata
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // unique local
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link local
                || (v6.segments()[0] & 0xffc0) == 0xfec0 // site local
                || v6.to_ipv4()
                    .map(|v| is_internal(&IpAddr::V4(v)))
                    .unwrap_or(false)
        }
    }
}

/// The host of a URL's authority, and whether the authority carried
/// userinfo (`http://user:pass@host`).
///
/// One parser for every URL in the crate: the egress rule and the brain's
/// key-transport rule must not disagree about what the host of a URL is.
fn authority_of(rest: &str) -> crate::Res<(String, bool)> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let userinfo = authority.contains('@');
    // The host is after the last `@`: `http://localhost:8123@evil.example`
    // reaches evil.example.
    let authority = authority.rsplit('@').next().unwrap_or("");
    // An IPv6 literal is bracketed: `[::1]:8787`.
    let (host, bracketed) = if let Some(end) = authority.strip_prefix('[').and_then(|a| a.find(']'))
    {
        (&authority[1..=end], true)
    } else {
        (authority.split(':').next().unwrap_or(""), false)
    };
    if host.is_empty() {
        return crate::die("URL has no host");
    }
    let host = host.to_lowercase();
    // Reject non-standard numeric host forms that curl would interpret differently.
    // Only allow standard dotted-quad IPv4, IPv6 literals, and valid hostnames.
    if !is_valid_host(&host) {
        return crate::die(format!("egress refused: {} is not a valid host", host));
    }
    if bracketed {
        // An IPv6 literal must parse as an address: `foo:bar` is not one.
        host.parse::<IpAddr>().map_err(|_| {
            crate::Error::Msg(format!("egress refused: {} is not a valid host", host))
        })?;
    }
    Ok((host, userinfo))
}

/// The scheme and host of a URL, as curl will see them.
///
/// `plaintext` is true when the URL travels over plain http.  The URL must
/// name its scheme: a URL without one would let curl guess, and curl guesses
/// http.
pub(crate) fn target_of(url: &str) -> crate::Res<(bool, String)> {
    let lower = url.to_ascii_lowercase();
    let (plaintext, rest) = if lower.starts_with("http://") {
        (true, &url["http://".len()..])
    } else if lower.starts_with("https://") {
        (false, &url["https://".len()..])
    } else if lower.contains("://") {
        return crate::die(format!("unsupported URL scheme: {}", url));
    } else {
        return crate::die(format!("a URL must name its scheme: {}", url));
    };
    let (host, userinfo) = authority_of(rest)?;
    // Userinfo is not the host: `http://localhost:8123@evil.example` reaches
    // evil.example.  It is refused outright, because it would put a password
    // in the command line.
    if userinfo {
        return crate::die("a URL must not contain userinfo");
    }
    Ok((plaintext, host))
}

/// True when the host means "this machine".
pub(crate) fn is_loopback_host(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

/// Validate that the host is a standard format: dotted-quad IPv4, IPv6, or hostname.
/// Rejects octal (0177.0.0.1), decimal (2130706433), hex (0x7f000001), and short forms (127.1).
fn is_valid_host(host: &str) -> bool {
    // IPv6 literal (already extracted without brackets).
    if host.contains(':') && !host.contains('.') {
        // Could be IPv6; let the parser decide later.
        return true;
    }
    // Check for dotted-quad IPv4: four decimal octets 0-255.
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let parts: Vec<&str> = host.split('.').collect();
        if parts.len() != 4 {
            return false; // Short form like 127.1, or decimal like 2130706433
        }
        for part in parts {
            if part.is_empty() || part.len() > 3 {
                return false;
            }
            // Reject leading zeros (octal) like 0177.
            if part.len() > 1 && part.starts_with('0') {
                return false;
            }
            if let Ok(n) = part.parse::<u32>() {
                if n > 255 {
                    return false;
                }
            } else {
                return false;
            }
        }
        return true;
    }
    // Hostname: alphanumeric, dots, hyphens; no leading/trailing hyphen; no consecutive dots.
    if host.starts_with('-') || host.ends_with('-') || host.contains("..") {
        return false;
    }
    // A hex form like `0x7f000001` is an IPv4 address to curl.
    if host.starts_with("0x") && host[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// Check a URL against the egress rules.
pub fn check(url: &str, settings: &Settings) -> crate::Res<()> {
    check_and_pin(url, settings).map(|_| ())
}

/// Check a URL and, for a hostname, return a curl `--resolve` pin so the
/// address that passed the egress rule is the address curl connects to.
pub fn check_and_pin(url: &str, settings: &Settings) -> crate::Res<Option<String>> {
    // target_of refuses userinfo, a bad scheme and numeric host tricks in one
    // parser, so the egress check and the command that runs curl agree.
    let (_, host) = target_of(url)?;
    let allowed = settings.egress_allow.iter().any(|allowed| {
        host == *allowed || (allowed.starts_with('.') && host.ends_with(allowed.as_str()))
    });
    if !allowed {
        if BLOCKED_HOSTS.contains(&host.as_str()) {
            return crate::die(format!("egress refused: {} is internal", host));
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            if is_internal(&ip) {
                return crate::die(format!("egress refused: {} is internal", host));
            }
            return Ok(None);
        }
    } else if host.parse::<IpAddr>().is_ok() {
        // An allowlisted IP literal needs no resolution or pin.
        return Ok(None);
    }
    let port = port_of(url)?;
    use std::net::ToSocketAddrs;
    let addrs: Vec<IpAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| crate::Error::Msg(format!("egress refused: cannot resolve {}: {}", host, e)))?
        .map(|a| a.ip())
        .collect();
    // The allowlist decides policy; it does not skip the pin. A name allowed
    // to resolve internally still gets pinned to the address checked here.
    if addrs.is_empty() || (!allowed && addrs.iter().any(is_internal)) {
        return crate::die(format!(
            "egress refused: {} resolves to an internal address",
            host
        ));
    }
    // Prefer IPv4 when both families answer: a machine without IPv6 must not
    // lose a host that has an A record.
    let ip = addrs
        .iter()
        .find(|ip| ip.is_ipv4())
        .or_else(|| addrs.first())
        .expect("addrs is not empty");
    let pin_addr = match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{}]", v6),
    };
    Ok(Some(format!("{}:{}:{}", host, port, pin_addr)))
}

fn port_of(url: &str) -> crate::Res<u16> {
    let lower = url.to_ascii_lowercase();
    let (default, rest) = if lower.starts_with("http://") {
        (80u16, &url["http://".len()..])
    } else if lower.starts_with("https://") {
        (443u16, &url["https://".len()..])
    } else {
        return crate::die("only http(s) URLs are allowed");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    let port = if let Some(inner) = authority.strip_prefix('[') {
        inner
            .split_once(']')
            .and_then(|(_, tail)| tail.strip_prefix(':'))
            .unwrap_or("")
    } else {
        authority.rsplit_once(':').map(|(_, p)| p).unwrap_or("")
    };
    if port.is_empty() {
        return Ok(default);
    }
    match port.parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => crate::die(format!("URL has an invalid port: {}", port)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings::default()
    }

    #[test]
    fn internal_targets_are_refused() {
        let s = settings();
        for url in [
            "http://127.0.0.1:8787/memory",
            "http://localhost:8787/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.5/admin",
            "http://192.168.1.1/",
            "http://[::1]/",
        ] {
            assert!(check(url, &s).is_err(), "should refuse {}", url);
        }
    }

    #[test]
    fn public_targets_pass() {
        let s = settings();
        assert!(check("https://example.com/docs", &s).is_ok());
        assert!(check("http://93.184.216.34/", &s).is_ok());
    }

    #[test]
    fn the_allow_list_opens_a_host() {
        let mut s = settings();
        s.egress_allow = vec!["127.0.0.1".to_string()];
        assert!(check("http://127.0.0.1:8787/memory", &s).is_ok());
    }

    #[test]
    fn numeric_host_forms_are_refused() {
        let s = settings();
        for url in [
            "http://0177.0.0.1:8787/", // octal
            "http://2130706433/",      // decimal
            "http://0x7f000001/",      // hex
            "http://127.1/",           // short form
        ] {
            assert!(check(url, &s).is_err(), "should refuse {}", url);
        }
    }

    #[test]
    fn a_target_names_its_scheme_and_host() {
        assert_eq!(
            target_of("https://example.com/v1").unwrap(),
            (false, "example.com".to_string())
        );
        assert_eq!(
            target_of("HTTP://Example.COM/v1").unwrap(),
            (true, "example.com".to_string())
        );
        assert_eq!(
            target_of("http://[::1]:8000/v1").unwrap(),
            (true, "::1".to_string())
        );
    }

    #[test]
    fn a_target_without_a_scheme_is_refused() {
        // Curl would guess http, so the caller must say which scheme it means.
        assert!(target_of("example.com/v1").is_err());
        assert!(target_of("ftp://example.com/v1").is_err());
        assert!(target_of("//example.com/v1").is_err());
    }

    #[test]
    fn a_target_without_a_host_is_refused() {
        for url in ["http://", "http:///v1", "http://:8000/v1"] {
            assert!(target_of(url).is_err(), "{} must be refused", url);
        }
    }

    #[test]
    fn userinfo_is_refused_on_every_egress_path() {
        let s = settings();
        for url in [
            "http://localhost:8123@evil.example/v1",
            "https://user:pass@example.com/v1",
        ] {
            assert!(check(url, &s).is_err(), "should refuse {}", url);
            assert!(check_and_pin(url, &s).is_err(), "should refuse {}", url);
        }
    }

    #[test]
    fn an_allowlisted_hostname_is_still_pinned() {
        let mut s = settings();
        s.egress_allow = vec!["example.com".to_string()];
        let pin = check_and_pin("https://example.com/docs", &s)
            .unwrap()
            .expect("an allowlisted hostname must still be pinned");
        assert!(pin.starts_with("example.com:443:"), "{}", pin);
    }

    #[test]
    fn extra_internal_ranges_are_refused() {
        let s = settings();
        for url in [
            "http://224.0.0.1/",
            "http://240.0.0.1/",
            "http://198.18.0.1/",
            "http://192.0.0.1/",
            "http://[ff02::1]/",
        ] {
            assert!(check(url, &s).is_err(), "should refuse {}", url);
        }
    }

    #[test]
    fn a_target_with_userinfo_is_refused() {
        // `http://localhost:8123@evil.example` reaches evil.example, not
        // localhost, and it would put a password in the command line.
        assert!(target_of("http://localhost:8123@evil.example/v1").is_err());
        assert!(target_of("http://user:pass@evil.example/v1").is_err());
    }

    #[test]
    fn bogus_ipv6_literal_is_refused() {
        assert!(target_of("http://[foo:bar]/v1").is_err());
        // An IPv4-mapped literal is refused too: stricter than curl, but a
        // literal that curl reads differently is not worth the ambiguity.
        assert!(target_of("http://[::ffff:127.0.0.1]/v1").is_err());
    }

    #[test]
    fn numeric_host_form_is_refused() {
        for url in [
            "http://0177.0.0.1/v1",
            "http://2130706433/v1",
            "http://0x7f000001/v1",
            "http://0X7f000001/v1",
            "http://127.1/v1",
        ] {
            assert!(target_of(url).is_err(), "{} must be refused", url);
        }
    }

    #[test]
    fn hex_like_hostname_is_allowed() {
        // `0xcompany` is a hostname, not an address: only a full hex number
        // after `0x` is refused.  The rule must not over-refuse.
        assert!(target_of("http://0xcompany/v1").is_ok());
        assert!(target_of("http://0x.example.com/v1").is_ok());
        // And it must still refuse the address form.
        assert!(target_of("http://0x7f000001/v1").is_err());
        assert!(target_of("http://0X7f000001/v1").is_err());
    }

    #[test]
    fn a_mixed_case_url_reaches_the_host_rule() {
        // The scheme is case-insensitive, as curl reads it, so an uppercase
        // scheme must not stop at the scheme: the URL has to reach the host
        // rule, or an internal host would pass.
        let s = settings();
        let err = check("HTTP://127.0.0.1:8787/memory", &s)
            .expect_err("an internal host must be refused")
            .to_string();
        assert!(err.contains("internal"), "wrong error: {}", err);
        // A public host still passes.
        assert!(check("HTTP://example.com/docs", &s).is_ok());
    }

    #[test]
    fn a_public_hostname_is_pinned_to_the_address_it_resolved_to() {
        let s = settings();
        let pin = check_and_pin("https://example.com/docs", &s)
            .unwrap()
            .expect("a hostname must be pinned");
        assert!(pin.starts_with("example.com:443:"), "{}", pin);
        assert_eq!(check_and_pin("http://93.184.216.34/", &s).unwrap(), None);
    }

    #[test]
    fn a_name_that_does_not_resolve_is_refused() {
        let s = settings();
        let err = check("https://does-not-exist.invalid/", &s)
            .expect_err("a resolution failure must fail closed")
            .to_string();
        assert!(err.contains("egress refused"), "wrong error: {}", err);
    }

    #[test]
    fn only_loopback_hosts_are_loopback() {
        for host in ["127.0.0.1", "127.1.2.3", "::1", "localhost"] {
            assert!(is_loopback_host(host), "{} is loopback", host);
        }
        for host in ["example.com", "169.254.169.254", "0.0.0.0", "::2"] {
            assert!(!is_loopback_host(host), "{} is not loopback", host);
        }
    }
}
