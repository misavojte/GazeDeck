//! `host_spec`: the manifest's `system` block, the machine a recording ran on (latency numbers need
//! it).
//! Best effort: a failed query is `null` for its own field only. `ram_bytes` is usable physical
//! memory, not installed modules.

use serde_json::Value;

pub(super) fn host_spec() -> Value {
    let (cpu, ram_bytes) = query();
    assemble(cpu, ram_bytes)
}

/// CPU name is cut at its first NUL and trimmed; empty is `null`.
fn assemble(cpu: Option<String>, ram_bytes: Option<u64>) -> Value {
    let cpu = cpu.and_then(|raw| {
        let cut = raw.split('\0').next().unwrap_or("").trim();
        (!cut.is_empty()).then(|| cut.to_string())
    });
    serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpu": cpu,
        "ram_bytes": ram_bytes,
        "logical_cores": std::thread::available_parallelism().map(std::num::NonZeroUsize::get).ok(),
    })
}

#[cfg(windows)]
fn query() -> (Option<String>, Option<u64>) {
    (win32::cpu_name(), win32::ram_bytes())
}

#[cfg(target_os = "macos")]
fn query() -> (Option<String>, Option<u64>) {
    fn sysctl(name: &str) -> Option<String> {
        std::process::Command::new("sysctl").args(["-n", name]).output().ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
    }
    (
        sysctl("machdep.cpu.brand_string"),
        sysctl("hw.memsize").and_then(|s| s.trim().parse().ok()),
    )
}

#[cfg(target_os = "linux")]
fn query() -> (Option<String>, Option<u64>) {
    (
        std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(str::to_string)
        }),
        std::fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("MemTotal"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|kb| kb.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        }),
    )
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn query() -> (Option<String>, Option<u64>) {
    (None, None)
}

#[cfg(windows)]
mod win32 {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Raw (NULs and edge spaces are [`super::assemble`]'s job).
    pub(super) fn cpu_name() -> Option<String> {
        let key = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let value = wide("ProcessorNameString");
        let mut bytes: u32 = 0;
        // SAFETY: valid NUL-terminated key and value names; a null buffer asks for the size.
        let rc = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ,
                std::ptr::null_mut(), std::ptr::null_mut(), &mut bytes)
        };
        if rc != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        // SAFETY: `buf` holds `bytes` bytes, the size the first call returned.
        let rc = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ,
                std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes)
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        buf.truncate((bytes as usize) / 2);
        Some(String::from_utf16_lossy(&buf))
    }

    pub(super) fn ram_bytes() -> Option<u64> {
        // SAFETY: MEMORYSTATUSEX is plain data; zeroed is a valid value.
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        // The call fails without the struct's own size here.
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `status` is a live, sized MEMORYSTATUSEX.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No cfg skip, so a Windows arm that queries nothing fails here.
    #[test]
    fn host_spec_names_cpu_and_ram() {
        let spec = host_spec();
        for key in ["os", "arch", "logical_cores"] {
            assert!(!spec[key].is_null(), "{key} missing: {spec}");
        }
        let cpu = spec["cpu"].as_str().unwrap_or_else(|| panic!("no cpu name: {spec}"));
        assert!(!cpu.is_empty() && !cpu.contains('\0'), "cpu {cpu:?}");
        assert_eq!(cpu, cpu.trim(), "cpu has edge whitespace");
        let ram = spec["ram_bytes"].as_u64().unwrap_or_else(|| panic!("no ram_bytes: {spec}"));
        assert!(ram > 1 << 30, "ram_bytes {ram}");
    }

    #[test]
    fn a_failed_host_query_nulls_only_its_field() {
        let spec = assemble(Some("  Intel(R) Core(TM) i7\0\0".into()), Some(8 << 30));
        assert_eq!(spec["cpu"], "Intel(R) Core(TM) i7");
        assert_eq!(spec["ram_bytes"], 8u64 << 30);
        for junk in ["\0", "   ", " \0 "] {
            assert!(assemble(Some(junk.into()), Some(1)).get("cpu").unwrap().is_null(), "{junk:?}");
        }
        let spec = assemble(Some("Apple M2".into()), None);
        assert!(spec["ram_bytes"].is_null());
        assert_eq!(spec["cpu"], "Apple M2");
        for key in ["os", "arch", "logical_cores"] {
            assert!(!spec[key].is_null(), "{key} nulled by a failed ram query");
        }
        let spec = assemble(None, Some(1));
        assert!(spec["cpu"].is_null());
        assert_eq!(spec["ram_bytes"], 1);
    }
}
