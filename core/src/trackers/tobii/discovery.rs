//! How a Pro Glasses 3 announces itself: a private service type, name is the serial-derived hostname.

use crate::device::tracker_spec::ServiceSpec;

const SERVICE_TYPE: &str = "_tobii-g3api._tcp.local.";

pub const SPEC: ServiceSpec = ServiceSpec {
    service_type: SERVICE_TYPE,
    // A private service type: nothing else advertises on it.
    accepts: |_| true,
    identify: parse_service_name,
};

/// `tg03b-080200045321._tobii-g3api._tcp.local.` → `tg03b-080200045321`, both display name and hardware id (the unit advertises one serial-derived hostname).
fn parse_service_name(fullname: &str) -> (Option<String>, Option<String>) {
    let hostname = fullname
        .strip_suffix(&format!(".{SERVICE_TYPE}"))
        .map(std::string::ToString::to_string);
    (hostname.clone(), hostname)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_strips_service_suffix() {
        assert_eq!(
            parse_service_name("tg03b-080200045321._tobii-g3api._tcp.local."),
            (Some("tg03b-080200045321".into()), Some("tg03b-080200045321".into()))
        );
        assert_eq!(parse_service_name("garbage"), (None, None));
    }
}
