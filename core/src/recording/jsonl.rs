//! `write_row`, `write_index_row`, `wall_now`: one JSONL row on disk.

use super::*;

/// Serialise one row into `scratch`, append to `w` as a JSONL line. The reused buffer keeps rows
/// atomic with no per-row allocation (200 Hz gaze path).
/// A failure is returned, never logged here: the caller counts it and reports onset once
/// (`WriteFailures`). `Err` = row absent; `Ok` = in the stream whole once it closes.
/// The zstd encoder may take part of a row, then fail to flush the block: that row is committed
/// (`Ok`), its untaken tail kept in `held` and written before the next row; while it cannot be,
/// later rows are refused whole. So no half line mid-file (`read_jsonl_zst` would read it as
/// corrupt). [`finish_rows`] writes the tail at close.
pub(super) fn write_row<T: Serialize, W: Write>(
    value: &T,
    scratch: &mut Vec<u8>,
    w: &mut W,
    held: &mut Vec<u8>,
) -> std::io::Result<()> {
    write_held(w, held)?;
    scratch.clear();
    serde_json::to_writer(&mut *scratch, value).map_err(std::io::Error::other)?;
    scratch.push(b'\n');
    let mut done = 0;
    while done < scratch.len() {
        match w.write(&scratch[done..]) {
            Ok(0) if done == 0 => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) if n > 0 => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if done == 0 => return Err(e),
            _ => {
                held.extend_from_slice(&scratch[done..]);
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Write the tail of a row the encoder took only part of; on failure keep the rest.
pub(super) fn write_held<W: Write>(w: &mut W, held: &mut Vec<u8>) -> std::io::Result<()> {
    while !held.is_empty() {
        match w.write(held) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                held.drain(..n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Opens every recording stream file (device streams, video, journal, consumer). Append keeps
/// the video's NAL offsets exact across reopen. On Windows std's append handle has
/// FILE_APPEND_DATA without FILE_WRITE_DATA, which NT flush accepts; if a sync is ever refused
/// there, set `OpenOptionsExt::access_mode` here (`.write(true)` is a no-op: append wins in std).
pub(super) fn open_stream_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

/// A sink whose data can be forced to disk at close.
pub trait SyncToDisk {
    fn sync_to_disk(&self) -> std::io::Result<()>;
}

impl SyncToDisk for std::fs::File {
    fn sync_to_disk(&self) -> std::io::Result<()> {
        crate::recording_format::sync_to_disk(self)
    }
}

impl<W: Write + SyncToDisk> SyncToDisk for std::io::BufWriter<W> {
    fn sync_to_disk(&self) -> std::io::Result<()> {
        self.get_ref().sync_to_disk()
    }
}

/// Close a row stream: held tail, zstd frame, then the sink, flushed and synced here (a drop would
/// discard a failed flush, and a footer must not say complete over a tail the disk never took).
/// `Err`: stream cut short.
pub(super) fn finish_rows<W: Write + SyncToDisk>(
    mut enc: ZstdEncoder<'static, W>,
    held: &mut Vec<u8>,
) -> std::io::Result<()> {
    write_held(&mut enc, held)?;
    let mut w = enc.finish()?;
    w.flush()?;
    w.sync_to_disk()
}

/// A unit with no timestamp is skipped (`Ok`); an untimed parameter set is normally absorbed by the
/// next frame.
pub(super) fn write_index_row<W: Write>(
    au: &AccessUnit,
    seq: &mut u64,
    scratch: &mut Vec<u8>,
    w: &mut W,
    held: &mut Vec<u8>,
) -> std::io::Result<()> {
    let Some(device_ts) = au.device_ts else { return Ok(()) };
    let row = VideoIndexRow {
        seq: *seq,
        device_ts,
        offset: au.offset,
        len: au.len,
        keyframe: au.keyframe,
        gap_before: au.gap_before,
    };
    *seq += 1;
    write_row(&row, scratch, w, held)
}

/// Host wall-clock Unix seconds (`wall_ts`), never for cross-stream alignment. One definition
/// (`crate::clock`) so arrival stamps compare.
pub(super) fn wall_now() -> f64 {
    crate::clock::host_wall_s()
}
