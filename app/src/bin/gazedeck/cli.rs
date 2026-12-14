//! Argument parsing for `gazedeck record`: `RecordOptions`, `parse_record_options`.

use std::time::Duration;
use gazedeck_core::device::DeviceType;
use super::*;

pub(crate) struct RecordOptions {
    pub(crate) profile: Option<String>,
    pub(crate) devices: Vec<DeviceArg>,
    pub(crate) label: Option<String>,
    pub(crate) duration: Option<Duration>,
    pub(crate) connect_timeout: Duration,
    pub(crate) all_events: bool,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            profile: None,
            devices: Vec::new(),
            label: None,
            duration: None,
            connect_timeout: gazedeck_app::session::CONNECT_TIMEOUT,
            all_events: false,
        }
    }
}

/// One `--device` value: a listed device's label or serial, or a tracker typed by address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DeviceArg {
    Named(String),
    Address { vendor: DeviceType, address: String, port: u16 },
}

/// `neon@<address>` / `g3@<address>` (prefix any case) is an address, read as the GUI form reads it (`IP`, `IP:port`, `http://IP:port/`); anything else names a device.
///
/// # Errors
///
/// Usage: the address refused by [`TypedAddress::parse`](gazedeck_app::devices::TypedAddress::parse).
pub(crate) fn parse_device_arg(v: &str) -> Result<DeviceArg, Failure> {
    let lower = v.to_ascii_lowercase();
    let (vendor, rest) = if lower.starts_with("neon@") {
        (DeviceType::Neon, &v[5..])
    } else if lower.starts_with("g3@") {
        (DeviceType::TobiiG3, &v[3..])
    } else {
        return Ok(DeviceArg::Named(v.to_string()));
    };
    let t = gazedeck_app::devices::TypedAddress::parse(vendor, rest).map_err(|why| Failure::Usage(format!("--device {v}: {why}")))?;
    Ok(DeviceArg::Address { vendor, address: t.host, port: t.port })
}

pub(crate) fn parse_record_options(args: &[String]) -> Result<RecordOptions, Failure> {
    let mut opts = RecordOptions::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| Failure::Usage(format!("{arg} needs a value")))
        };
        match arg.as_str() {
            "--profile" => opts.profile = Some(value()?),
            "--device" => opts.devices.push(parse_device_arg(&value()?)?),
            "--label" => opts.label = Some(value()?),
            "--duration" => {
                let v = value()?;
                opts.duration = Some(Duration::from_secs_f64(
                    v.parse::<f64>()
                        .map_err(|_| Failure::Usage(format!("--duration wants seconds, got {v}")))?,
                ));
            }
            "--connect-timeout" => {
                let v = value()?;
                opts.connect_timeout = Duration::from_secs_f64(v.parse::<f64>().map_err(|_| {
                    Failure::Usage(format!("--connect-timeout wants seconds, got {v}"))
                })?);
            }
            "--events" => match value()?.as_str() {
                "all" => opts.all_events = true,
                "default" => opts.all_events = false,
                other => return Err(Failure::Usage(format!("--events takes `default` or `all`, got {other}"))),
            },
            other => return Err(Failure::Usage(format!("unknown option for record: {other}"))),
        }
    }
    Ok(opts)
}
