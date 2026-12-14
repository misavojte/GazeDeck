//! `render_csv`: `delivery.csv`, one row per consumer echo.

use super::*;

pub(super) const CSV_HEADER: &str = "peer,device_id,device_ts,emit_wall_s,arrival_wall_s,c_rt_ms,recv_ms_k,done_ms_k,o_k_ms,c_fwd_ms,c_back_ms,d1_ms";

pub(super) fn opt<T: std::fmt::Display>(v: Option<T>, out: &mut String) {
    if let Some(v) = v {
        out.push_str(&v.to_string());
    }
    out.push(',');
}

pub(super) fn opt_f(v: Option<f64>, decimals: usize, out: &mut String) {
    if let Some(v) = v {
        out.push_str(&format!("{v:.decimals$}"));
    }
    out.push(',');
}

/// Seconds to microseconds, ms to three decimals, empty for fields an echo did not carry.
#[must_use]
pub fn render_csv(rows: &[EchoRow]) -> String {
    let mut out = String::with_capacity(CSV_HEADER.len() + 1 + rows.len() * 160);
    out.push_str(CSV_HEADER);
    out.push('\n');
    for r in rows {
        out.push_str(&r.peer);
        out.push(',');
        opt(r.device_id, &mut out);
        opt_f(r.device_ts, 6, &mut out);
        opt_f(r.emit_wall_s, 6, &mut out);
        opt_f(Some(r.arrival_wall_s), 6, &mut out);
        opt_f(r.c_rt_ms, 3, &mut out);
        opt_f(r.recv_ms_k, 3, &mut out);
        opt_f(r.done_ms_k, 3, &mut out);
        opt_f(r.o_k_ms, 3, &mut out);
        opt_f(r.c_fwd_ms, 3, &mut out);
        opt_f(r.c_back_ms, 3, &mut out);
        if let Some(v) = r.d1_ms {
            out.push_str(&format!("{v:.3}"));
        }
        out.push('\n');
    }
    out
}
