use std::collections::HashSet;
use std::error::Error;
use mdns_sd::{ScopedIp, ServiceDaemon, ServiceEvent};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use log::{info, warn};

use crate::device::tracker_spec::TrackerSpec;
use crate::device::DeviceType;

pub struct DiscoveredDevice {
    pub vendor: DeviceType,
    pub name: String,
    pub ip_address: String,
    /// HTTP API port (Pupil status / Tobii web API).
    pub port: u16,
    /// Pupil Labs: phone name from `PI monitor:<name>:<id>` service name.
    /// Tobii: serial-derived hostname (e.g. `tg03b-080200045321`).
    pub phone_name: Option<String>,
    /// Pupil Labs: hardware ID from `PI monitor:<name>:<id>` service name.
    /// Tobii: same as `phone_name` (the serial number).
    pub phone_id: Option<String>,
}

// Service types, acceptance predicates and name parsing live with their tracker (`TrackerSpec::discovery`); this module browses, chooses an address and bounds the wait.

/// Third PTR query of one browse: queries at t = 0, 1, 3, 7, 15 s (RFC 6762 §5.2, doubling). Three attempts tolerate two lost multicast packets and finish at t = 3 s.
const THIRD_QUERY_AT: Duration = Duration::from_secs(3);

/// Worst-case shared-record (PTR) response delay: 20-120 ms (RFC 6762 §6.3).
const SHARED_RECORD_REPLY_DELAY: Duration = Duration::from_millis(120);

/// mdns-sd SRV/TXT resolve retransmission period: a service found by the third query needs this long to resolve, the only usable event.
const RESOLVE_SETTLE: Duration = Duration::from_millis(500);

/// Total wall-clock bound on one browse: 3 s + 0.12 s + 0.5 s = 3.62 s, each term derived. A fourth query (t = 7 s, 7.62 s total) no longer fits under the frontend's 10 s discovery poll with per-device HTTP probing (5 s timeout, sequential).
///
/// A deadline, not an inter-event gap: a gap reset by every event let a nominal 5 s scan run to ~12 s.
pub const BROWSE_DEADLINE: Duration = Duration::from_millis(
    THIRD_QUERY_AT.as_millis() as u64
        + SHARED_RECORD_REPLY_DELAY.as_millis() as u64
        + RESOLVE_SETTLE.as_millis() as u64,
);

/// How long to wait for the daemon to acknowledge `shutdown()` (multicast sockets released before returning): ~500x the sub-millisecond expected cost. Expiry is not an error: the thread is abandoned to the OS.
const DAEMON_SHUTDOWN_WAIT: Duration = Duration::from_millis(500);

/// Choose one IPv4 address for a resolved service, deterministically (Pupil services advertise as `PI monitor:<phone>:<hw_id>._http._tcp.local.`).
///
/// IPv4-only: the address is interpolated into `http://{address}:{port}` and `rtsp://...` and parsed by `url`, which rejects every IPv6 form this code can produce (unbracketed literals, zone IDs; brackets are no fix, RFC 9844 forbids zone IDs on the wire).
///
/// Totally ordered: `get_addresses()` is a `HashSet` and a phone on Wi-Fi and USB tether advertises two A records; an unordered pick made the device appear to move and defeated the `phone_id.unwrap_or(ip_address)` dedup key.
fn pick_ipv4(addresses: &HashSet<ScopedIp>) -> Option<Ipv4Addr> {
    let mut best: Option<(u8, [u8; 4])> = None;

    for scoped in addresses {
        let ScopedIp::V4(v4) = scoped else { continue };
        let addr = *v4.addr();
        if addr.is_loopback() || addr.is_unspecified() || addr.is_broadcast() || addr.is_multicast()
        {
            continue;
        }

        // Reachability first, octets only as tiebreak. Rank 2 is 169.254/16 (RFC 3927, no DHCP lease) and sorts below 192.168/16, so octets alone would prefer it. Rank 0 beats 1: `interface_ids()` records the local interface the A record arrived on, mdns-sd's only reachability signal; an empty list means "no attribution", demoted not dropped.
        // `interface_ids()` is a slice read; do not call `InterfaceId::get_addrs()` (syscall enumeration per call).
        let rank = if addr.is_link_local() {
            2
        } else if v4.interface_ids().is_empty() {
            1
        } else {
            0
        };

        // `octets()` compares numerically for IPv4: `(rank, octets)` is a total order, byte-identical winner every scan.
        let key = (rank, addr.octets());
        if best.is_none_or(|current| key < current) {
            best = Some(key);
        }
    }

    best.map(|(_, octets)| Ipv4Addr::from(octets))
}

fn browse_until(
    mdns: &ServiceDaemon,
    service_type: &'static str,
    deadline: Instant,
) -> Result<Vec<ServiceEvent>, Box<dyn Error + Send + Sync>> {
    let receiver = mdns.browse(service_type)?;
    let mut events = Vec::new();
    let mut last_productive: Option<Instant> = None;

    // Budget recomputed from `deadline` each iteration so an event never extends the scan ([`BROWSE_DEADLINE`]). `Instant` is right: a duration, not cross-stream alignment.
    while let Some(budget) = deadline.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(budget) {
            Ok(event) => {
                if matches!(
                    &event,
                    ServiceEvent::ServiceFound(..) | ServiceEvent::ServiceResolved(..)
                ) {
                    last_productive = Some(Instant::now());
                }
                events.push(event);
            }
            // Deadline reached or daemon gone: report what we have. A synchronous recomputed timeout is the sanctioned shape, not a `select!` race.
            Err(_) => break,
        }
    }

    // Never truncate silently: a set cut off at the deadline must read as "cut off", not "not on the network".
    if last_productive.is_some_and(|t| t.elapsed() < RESOLVE_SETTLE) {
        warn!(
            "{service_type}: browse deadline ({} ms) reached while instances were still \
             resolving -- this scan's device list may be short",
            BROWSE_DEADLINE.as_millis()
        );
    }

    Ok(events)
}

/// Discover devices via mDNS: one browse per tracker spec in `specs` (`trackers::discover_devices` passes every registered one), concurrent, each result tagged with its [`DeviceType`].
///
/// Takes no duration: the bound is the derived `BROWSE_DEADLINE`; a caller-supplied inter-event gap once let a scan run to ~12 s.
pub async fn discover_devices(specs: &[&'static TrackerSpec]) -> Result<Vec<DiscoveredDevice>, Box<dyn Error + Send + Sync>> {
    // One daemon for every service type (clones are handles onto one thread): fewer OS threads, socket binds and IGMP churn per scan.
    let mdns = ServiceDaemon::new()?;

    // One deadline shared by every browse, taken before any starts.
    let deadline = Instant::now() + BROWSE_DEADLINE;

    // One browse per registered tracker; the service type comes from its spec.
    let handles: Vec<_> = specs
        .iter()
        .map(|spec| {
            let daemon = mdns.clone();
            let service_type = spec.discovery.service_type;
            tokio::task::spawn_blocking(move || browse_until(&daemon, service_type, deadline))
        })
        .collect();

    // Collect every join before any `?`: an early return would skip the shutdown and leak the daemon thread with its sockets bound.
    let mut joined = Vec::with_capacity(handles.len());
    for handle in handles {
        joined.push(handle.await);
    }

    // `shutdown` already stops every browse via `cleanup()`, so `stop_browse` per type would be dead code. The wait is a blocking `recv`, hence the blocking pool.
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(status) = mdns.shutdown() {
            let _ = status.recv_timeout(DAEMON_SHUTDOWN_WAIT);
        }
    })
    .await;

    let mut discovered = Vec::new();
    for (spec, events) in specs.iter().zip(joined) {
        for event in events?? {
            let ServiceEvent::ServiceResolved(info) = event else { continue };
            let fullname = info.get_fullname().to_string();
            // Service types are not exclusive (the Neon shares `_http._tcp` with every printer): each tracker says which resolutions are its own.
            if !(spec.discovery.accepts)(&fullname) {
                continue;
            }
            // WARN, not a silent `continue`: an IPv6-only resolve would vanish, indistinguishable from the device not being on the network.
            let Some(ip) = pick_ipv4(info.get_addresses()) else {
                warn!(
                    "{fullname}: no usable IPv4 address, skipping (advertised: {:?})",
                    info.get_addresses()
                );
                continue;
            };
            let (phone_name, phone_id) = (spec.discovery.identify)(&fullname);
            info!("Resolved {} device: {fullname} at {ip}", spec.label_prefix);
            discovered.push(DiscoveredDevice {
                vendor: spec.device_type,
                name: fullname,
                ip_address: ip.to_string(),
                port: info.get_port(),
                phone_name,
                phone_id,
            });
        }
    }

    Ok(discovered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdns_sd::{InterfaceId, ScopedIpV4};
    use std::net::{IpAddr, Ipv6Addr};

    /// An A record attributed to a live local interface (rank 0).
    fn on_interface(addr: Ipv4Addr, name: &str, index: u32) -> ScopedIp {
        ScopedIp::V4(ScopedIpV4::new(
            addr,
            InterfaceId {
                name: name.to_string(),
                index,
            },
        ))
    }

    /// An A record with no interface attribution (rank 1).
    fn unattributed(addr: Ipv4Addr) -> ScopedIp {
        ScopedIp::from(IpAddr::V4(addr))
    }

    #[test]
    fn pick_ipv4_is_stable_across_scans_for_a_multi_homed_service() {
        // A phone on Wi-Fi and USB tether advertises two A records; each `HashSet` gets a fresh `RandomState`, so 100 rebuilds exercise 100 iteration orders.
        for _ in 0..100 {
            let mut addrs = HashSet::new();
            addrs.insert(on_interface(Ipv4Addr::new(192, 168, 1, 40), "en0", 4));
            addrs.insert(on_interface(Ipv4Addr::new(10, 42, 0, 7), "bridge100", 9));
            assert_eq!(pick_ipv4(&addrs), Some(Ipv4Addr::new(10, 42, 0, 7)));
        }
    }

    #[test]
    fn pick_ipv4_returns_none_for_an_ipv6_only_service() {
        let mut addrs = HashSet::new();
        addrs.insert(ScopedIp::from(IpAddr::V6(
            "fe80::1".parse::<Ipv6Addr>().unwrap(),
        )));
        addrs.insert(ScopedIp::from(IpAddr::V6(
            "2001:db8::5".parse::<Ipv6Addr>().unwrap(),
        )));
        assert_eq!(pick_ipv4(&addrs), None);
    }

    #[test]
    fn pick_ipv4_demotes_an_ipv4ll_address_below_a_routable_one() {
        // 169.254/16 sorts below 192.168/16, so octets alone would return the "DHCP failed" address.
        let mut addrs = HashSet::new();
        addrs.insert(on_interface(Ipv4Addr::new(169, 254, 13, 9), "en0", 4));
        addrs.insert(on_interface(Ipv4Addr::new(192, 168, 1, 40), "en0", 4));
        assert_eq!(pick_ipv4(&addrs), Some(Ipv4Addr::new(192, 168, 1, 40)));
    }

    #[test]
    fn pick_ipv4_prefers_an_interface_attributed_address_over_an_unattributed_one() {
        // Rank beats octets: 10.0.0.5 sorts lower but has no interface attribution.
        let mut addrs = HashSet::new();
        addrs.insert(unattributed(Ipv4Addr::new(10, 0, 0, 5)));
        addrs.insert(on_interface(Ipv4Addr::new(192, 168, 1, 40), "en0", 4));
        assert_eq!(pick_ipv4(&addrs), Some(Ipv4Addr::new(192, 168, 1, 40)));
    }

    #[test]
    fn pick_ipv4_skips_addresses_that_cannot_name_a_peer() {
        let mut addrs = HashSet::new();
        addrs.insert(unattributed(Ipv4Addr::new(127, 0, 0, 1)));
        addrs.insert(unattributed(Ipv4Addr::new(0, 0, 0, 0)));
        addrs.insert(unattributed(Ipv4Addr::new(255, 255, 255, 255)));
        assert_eq!(pick_ipv4(&addrs), None);

        addrs.insert(on_interface(Ipv4Addr::new(192, 168, 1, 40), "en0", 4));
        assert_eq!(pick_ipv4(&addrs), Some(Ipv4Addr::new(192, 168, 1, 40)));
    }

    #[test]
    fn pick_ipv4_returns_none_for_an_empty_candidate_set() {
        assert_eq!(pick_ipv4(&HashSet::new()), None);
    }

    #[test]
    fn browse_deadline_covers_three_query_attempts_but_never_waits_for_a_fourth() {
        // Pins both bounds. Lower: the third PTR query (t = 3 s) answers, delayed up to 120 ms, must land inside the deadline.
        assert!(
            BROWSE_DEADLINE > THIRD_QUERY_AT + SHARED_RECORD_REPLY_DELAY,
            "deadline {BROWSE_DEADLINE:?} cuts off the third query's answers"
        );
        // Upper: a fourth attempt (t = 7 s) would push a scan past the frontend's 10 s poll.
        assert!(
            BROWSE_DEADLINE < Duration::from_secs(7),
            "deadline {BROWSE_DEADLINE:?} reaches into a fourth query attempt"
        );
    }
}
