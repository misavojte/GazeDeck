//! An address the operator typed for a tracker (GUI form, CLI `--device`), read by one rule for both clients.

use gazedeck_core::device::DeviceType;

/// Host and control port of a typed tracker address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedAddress {
    pub host: String,
    pub port: u16,
}

impl TypedAddress {
    /// Reads `IP`, `IP:port`, `host`, or the device's web address (`http://IP:port/path`, scheme any case); port defaults to `vendor`'s control port.
    ///
    /// # Errors
    ///
    /// A lowercase cause fragment for the caller to prefix: no host, a port not 1-65535, an IPv6 address (trackers are reached over IPv4 or a host name), or a host holding a space.
    pub fn parse(vendor: DeviceType, text: &str) -> Result<Self, String> {
        let mut rest = text.trim();
        if let Some((scheme, after)) = rest.split_once("://") {
            if scheme.bytes().all(|b| b.is_ascii_alphabetic()) {
                rest = after;
            }
        }
        let rest = rest.find(['/', '?', '#']).map_or(rest, |end| &rest[..end]);
        if rest.contains('[') || rest.matches(':').count() > 1 {
            return Err("IPv6 addresses are not supported; type the IPv4 address or host name".into());
        }
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => {
                let port = port.parse::<u16>().ok().filter(|p| *p != 0).ok_or("port must be a number 1-65535")?;
                (host, port)
            }
            None => (rest, vendor.default_control_port()),
        };
        if host.is_empty() {
            return Err("names no address".into());
        }
        if host.contains(char::is_whitespace) {
            return Err("the address holds a space".into());
        }
        Ok(Self { host: host.to_string(), port })
    }
}
