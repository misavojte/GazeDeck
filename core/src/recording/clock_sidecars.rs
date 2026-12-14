//! `write_clock_pairs`, `write_clock_probe`: the per-device clock sidecars, written whole at stop.

use super::*;

/// Whole at stop on the caller's thread (~1 Hz pairs; the writer thread is joined).
pub(super) fn write_clock_pairs(dir: &Path, pairs: &[crate::telemetry::ClockPairRecord]) -> std::io::Result<()> {
    write_whole(
        &dir.join(CLOCK_PAIRS_FILE),
        pairs.iter().map(|r| ClockPairRow {
            stream: r.stream.to_owned(),
            media: r.media,
            device_s: r.pair.device_s,
            host_s: r.pair.host_s,
        }),
    )
}

pub(super) fn write_clock_probe(dir: &Path, rows: &[ClockProbeRow]) -> std::io::Result<()> {
    write_whole(&dir.join(CLOCK_PROBE_FILE), rows)
}

fn write_whole<T: serde::Serialize>(path: &Path, rows: impl IntoIterator<Item = T>) -> std::io::Result<()> {
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(path)?;
    let mut enc = ZstdEncoder::new(std::io::BufWriter::new(file), 3)?;
    for r in rows {
        serde_json::to_writer(&mut enc, &r)?;
        enc.write_all(b"\n")?;
    }
    let mut w = enc.finish()?;
    w.flush()?;
    crate::recording_format::sync_to_disk(w.get_ref())
}
