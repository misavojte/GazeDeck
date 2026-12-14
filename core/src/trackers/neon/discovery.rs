//! How a Neon announces itself (the Companion app's mDNS advertisement); browse, IPv4 selection, deadline and dedup are `device::discovery`'s.

use crate::device::tracker_spec::ServiceSpec;

/// The Companion app advertises on the shared `_http._tcp`, so other HTTP services resolve too: the name prefix is the only discriminator.
const SERVICE_TYPE: &str = "_http._tcp.local.";

pub const SPEC: ServiceSpec = ServiceSpec {
    service_type: SERVICE_TYPE,
    accepts: is_pupil_labs_service,
    identify: parse_service_name,
};

fn is_pupil_labs_service(fullname: &str) -> bool {
    fullname.starts_with("PI monitor:")
}

/// Read `phone_name` and `phone_id` from a `PI monitor:<name>:<id>` service name; the id is optional.
fn parse_service_name(fullname: &str) -> (Option<String>, Option<String>) {
    let name_part = fullname
        .strip_suffix(&format!(".{SERVICE_TYPE}"))
        .unwrap_or(fullname);

    let parts: Vec<&str> = name_part.splitn(3, ':').collect();
    match parts.as_slice() {
        [_, phone_name, phone_id] => (
            Some(phone_name.trim().to_string()),
            Some(phone_id.trim().to_string()),
        ),
        [_, phone_name] => (Some(phone_name.trim().to_string()), None),
        _ => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pupil_labs_identifier_matches_pi_monitor_prefix() {
        assert!(is_pupil_labs_service("PI monitor:foo:bar._http._tcp.local."));
        assert!(is_pupil_labs_service("PI monitor:"));
        assert!(!is_pupil_labs_service("Random._http._tcp.local."));
        assert!(!is_pupil_labs_service(""));
        assert!(!is_pupil_labs_service("pi monitor:foo._http._tcp.local."));
    }

    #[test]
    fn parse_service_name_full_format() {
        let (name, id) = parse_service_name("PI monitor:Phone-A:hwid123._http._tcp.local.");
        assert_eq!(name.as_deref(), Some("Phone-A"));
        assert_eq!(id.as_deref(), Some("hwid123"));
    }

    #[test]
    fn parse_service_name_without_hardware_id() {
        let (name, id) = parse_service_name("PI monitor:Phone-A._http._tcp.local.");
        assert_eq!(name.as_deref(), Some("Phone-A"));
        assert_eq!(id, None);
    }

    #[test]
    fn parse_service_name_unrecognised_returns_none() {
        let (name, id) = parse_service_name("garbage");
        assert_eq!(name, None);
        assert_eq!(id, None);
    }

    #[test]
    fn parse_service_name_trims_whitespace_around_components() {
        let (name, id) = parse_service_name("PI monitor: Phone-A : hwid123 ._http._tcp.local.");
        assert_eq!(name.as_deref(), Some("Phone-A"));
        assert_eq!(id.as_deref(), Some("hwid123"));
    }
}
