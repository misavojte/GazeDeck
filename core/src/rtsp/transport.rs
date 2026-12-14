//! `Transport` header parsing: server ports, client ports, source address.

use std::net::IpAddr;

/// Parse `server_port=N-M` (lone `N` reads as `N-(N+1)`) from the SETUP Transport header.
pub(crate) fn parse_server_ports(headers: &str) -> Option<(u16, u16)> {
    parse_transport_pair(headers, "server_port=")
}

/// `key=N-M` in the `;`-separated parameters. Lone `key=N` reads as `N-(N+1)` (RFC 2326 §12.39).
pub(super) fn parse_transport_pair(headers: &str, key: &str) -> Option<(u16, u16)> {
    let transport = extract_header(headers, "Transport")?;
    for part in transport.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix(key) {
            let mut nums = rest.split('-');
            let a: u16 = nums.next()?.trim().parse().ok()?;
            let b: u16 = match nums.next() {
                Some(s) => s.trim().parse().ok()?,
                None => a.checked_add(1)?,
            };
            return Some((a, b));
        }
    }
    None
}

/// The `source=` address a SETUP response may carry: where the server sends from, if not the control peer.
pub(crate) fn parse_transport_source(headers: &str) -> Option<IpAddr> {
    let transport = extract_header(headers, "Transport")?;
    transport
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("source="))
        .and_then(|s| s.trim().parse().ok())
}

/// The `ssrc=` a SETUP response may carry: eight hex digits (RFC 2326 §12.39).
pub(crate) fn parse_transport_ssrc(headers: &str) -> Option<u32> {
    let transport = extract_header(headers, "Transport")?;
    transport
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("ssrc="))
        .and_then(|s| u32::from_str_radix(s.trim(), 16).ok())
}

pub(crate) fn extract_header(headers: &str, name: &str) -> Option<String> {
    let prefix = format!("{name}:");
    for line in headers.lines() {
        let trimmed = line.trim();
        // get: a multibyte char across the boundary is a malformed line, not a panic.
        if trimmed.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
            && trimmed.len() > prefix.len()
        {
            return Some(trimmed[prefix.len()..].trim().to_string());
        }
    }
    None
}
