//! `Mp4Writer`: the recorded H.264 stream remuxed, not re-encoded, into an ISO-BMFF file with one sample per exported access unit and the device's own presentation times.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use gazedeck_core::decode::annex_b_nal_bodies;

use super::avc_parameter_sets::{slice_kind, AvcParameterSets, NAL_PPS, NAL_SPS};
use super::export_failure::{io_error, ExportFailure};
use super::scene_frames::{SceneFrames, TIMESCALE};

/// Seconds between the mp4 epoch (1904-01-01) and the Unix epoch.
const MP4_EPOCH_OFFSET_S: f64 = 2_082_844_800.0;

/// Bytes read from an access unit's start to find its first slice header; the whole unit is read only when parameter sets or SEI fill them.
const SLICE_HEAD_BYTES: u64 = 256;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mp4Summary {
    pub samples: usize,
    pub bytes: u64,
    /// In-band SPS or PPS differing from `avcC`: the stream changed format mid-recording, and players reading only `avcC` misdecode from there.
    pub parameter_set_changes: usize,
}

/// Writes `worldCamera.mp4`: `ftyp`, `mdat` (one chunk per sample, in order), `moov`. No `ctts` (B-frames are refused) and no edit list (frame 0 is at PTS 0).
pub struct Mp4Writer;

impl Mp4Writer {
    /// The first SPS and PPS at or before the first exported frame, from the index rows the export drops (the recording replays them at its start) and the first IDR.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no parameter sets before the first IDR.
    pub fn parameter_sets(
        video: &Path,
        rows: &[gazedeck_core::recording_format::VideoIndexRow],
        frames: &SceneFrames,
    ) -> Result<AvcParameterSets, ExportFailure> {
        let mut reader = BufReader::new(File::open(video).map_err(|e| io_error(video, e))?);
        let (mut sps, mut pps): (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
        let mut buf = Vec::new();
        for r in &rows[..=frames.dropped_before_first_keyframe] {
            read_unit(&mut reader, r.offset, r.len, &mut buf).map_err(|e| io_error(video, e))?;
            for nal in annex_b_nal_bodies(&buf) {
                let nal = trim_trailing_zeros(nal);
                match nal.first().map(|b| b & 0x1F) {
                    Some(NAL_SPS) => sps = Some(nal.to_vec()),
                    Some(NAL_PPS) => pps = Some(nal.to_vec()),
                    _ => {}
                }
            }
        }
        match (sps, pps) {
            (Some(s), Some(p)) => AvcParameterSets::new(&s, &p),
            _ => Err(ExportFailure::Refused(
                "the scene video has no parameter sets before its first keyframe (the recording lost them at its start, for example to a failed disk write), so it cannot be decoded".into(),
            )),
        }
    }

    /// Refuse a video with B-frames before anything is written. `rows` are the index from the first IDR on. The plan alone cannot see B-frames: in decode order their stamp is only behind the previous frame, which is also what a splice looks like.
    ///
    /// # Errors
    ///
    /// On I/O, and when an access unit's first slice is a B slice.
    pub fn refuse_b_frames(video: &Path, rows: &[gazedeck_core::recording_format::VideoIndexRow]) -> Result<(), ExportFailure> {
        let mut file = File::open(video).map_err(|e| io_error(video, e))?;
        let mut buf = Vec::new();
        for r in rows {
            read_unit(&mut file, r.offset, r.len.min(SLICE_HEAD_BYTES), &mut buf).map_err(|e| io_error(video, e))?;
            let mut kind = first_slice_kind(&buf);
            if kind.is_none() && r.len > SLICE_HEAD_BYTES {
                read_unit(&mut file, r.offset, r.len, &mut buf).map_err(|e| io_error(video, e))?;
                kind = first_slice_kind(&buf);
            }
            if kind == Some(1) {
                return Err(ExportFailure::Refused(format!(
                    "the scene video has B-frames (access unit {} is one), which are shown in another order than they are decoded; the export cannot write them",
                    r.seq
                )));
            }
        }
        Ok(())
    }

    /// Remux `frames` out of `video` into `out`; a partial file is removed on failure.
    ///
    /// # Errors
    ///
    /// On I/O, and on a B slice (presentation order would differ from decode order, which needs a `ctts` table the index cannot fill).
    pub fn write(video: &Path, frames: &SceneFrames, params: &AvcParameterSets, t0: f64, out: &Path) -> Result<Mp4Summary, ExportFailure> {
        Self::write_sized(video, frames, params, t0, out, u64::from(u32::MAX))
    }

    /// [`Self::write`] with the largest `mdat` size and chunk offset as a parameter, so a test reaches the 64-bit forms (`largesize` `mdat`, `co64`) without writing 4 GiB.
    pub(super) fn write_sized(
        video: &Path,
        frames: &SceneFrames,
        params: &AvcParameterSets,
        t0: f64,
        out: &Path,
        max_32: u64,
    ) -> Result<Mp4Summary, ExportFailure> {
        let result = Self::write_inner(video, frames, params, t0, out, max_32);
        if result.is_err() {
            let _ = std::fs::remove_file(out);
        }
        result
    }

    fn write_inner(
        video: &Path,
        frames: &SceneFrames,
        params: &AvcParameterSets,
        t0: f64,
        out: &Path,
        max_32: u64,
    ) -> Result<Mp4Summary, ExportFailure> {
        let mut reader = BufReader::new(File::open(video).map_err(|e| io_error(video, e))?);
        let file = File::create(out).map_err(|e| io_error(out, e))?;
        let mut w = BufWriter::with_capacity(1 << 20, file);
        let wr = |e| io_error(out, e);

        let mut head = Vec::new();
        boxed(&mut head, b"ftyp", |b| {
            b.extend_from_slice(b"isom");
            b.extend_from_slice(&512u32.to_be_bytes());
            for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
                b.extend_from_slice(brand);
            }
        });
        // An 8-byte `free` box ahead of `mdat`: if the media outgrows a 32-bit size, the two become one 16-byte `mdat` header with a 64-bit size and no sample moves.
        let free_at = head.len() as u64;
        head.extend_from_slice(&8u32.to_be_bytes());
        head.extend_from_slice(b"free");
        head.extend_from_slice(&0u32.to_be_bytes());
        head.extend_from_slice(b"mdat");
        w.write_all(&head).map_err(wr)?;
        let mdat_at = free_at + 8;
        let mut pos = head.len() as u64;

        let mut sizes: Vec<u32> = Vec::with_capacity(frames.frames.len());
        let mut offsets: Vec<u64> = Vec::with_capacity(frames.frames.len());
        let mut summary = Mp4Summary::default();
        let mut buf = Vec::new();
        for (i, f) in frames.frames.iter().enumerate() {
            read_unit(&mut reader, f.offset, f.len, &mut buf).map_err(|e| io_error(video, e))?;
            let mut size = 0u64;
            offsets.push(pos);
            for nal in annex_b_nal_bodies(&buf) {
                let nal = trim_trailing_zeros(nal);
                if nal.is_empty() {
                    continue;
                }
                if slice_kind(nal) == Some(1) {
                    return Err(ExportFailure::Refused(format!(
                        "frame {i} of the scene video is a B-frame; the export keeps decode order as presentation order and cannot write it"
                    )));
                }
                let kind = nal[0] & 0x1F;
                if (kind == NAL_SPS && nal != params.sps.as_slice()) || (kind == NAL_PPS && nal != params.pps.as_slice()) {
                    summary.parameter_set_changes += 1;
                }
                let len = u32::try_from(nal.len()).map_err(|_| ExportFailure::Refused(format!("frame {i} holds a NAL unit over 4 GiB")))?;
                w.write_all(&len.to_be_bytes()).map_err(wr)?;
                w.write_all(nal).map_err(wr)?;
                size += 4 + u64::from(len);
            }
            sizes.push(u32::try_from(size).map_err(|_| ExportFailure::Refused(format!("frame {i} is over 4 GiB")))?);
            pos += size;
        }
        let mdat_size = pos - mdat_at;

        let moov = moov(frames, params, &sizes, &offsets, t0, max_32);
        w.write_all(&moov).map_err(wr)?;
        let mut file = w.into_inner().map_err(|e| io_error(out, e.into_error()))?;
        if let Some(small) = u32::try_from(mdat_size).ok().filter(|_| mdat_size <= max_32) {
            file.seek(SeekFrom::Start(mdat_at)).map_err(wr)?;
            file.write_all(&small.to_be_bytes()).map_err(wr)?;
        } else {
            file.seek(SeekFrom::Start(free_at)).map_err(wr)?;
            let mut large = Vec::with_capacity(16);
            large.extend_from_slice(&1u32.to_be_bytes());
            large.extend_from_slice(b"mdat");
            large.extend_from_slice(&(mdat_size + 8).to_be_bytes());
            file.write_all(&large).map_err(wr)?;
        }
        file.flush().map_err(wr)?;
        summary.samples = sizes.len();
        summary.bytes = pos + moov.len() as u64;
        Ok(summary)
    }
}

fn read_unit(reader: &mut (impl Read + Seek), offset: u64, len: u64, buf: &mut Vec<u8>) -> std::io::Result<()> {
    let len = usize::try_from(len).map_err(|_| std::io::Error::other("access unit too large"))?;
    reader.seek(SeekFrom::Start(offset))?;
    buf.resize(len, 0);
    reader.read_exact(buf)
}

/// `slice_type % 5` of the first parsable slice in an Annex B buffer.
fn first_slice_kind(buf: &[u8]) -> Option<u32> {
    annex_b_nal_bodies(buf).into_iter().find_map(|nal| slice_kind(trim_trailing_zeros(nal)))
}

/// A NAL unit never ends in a zero byte (`rbsp_trailing_bits`); trailing zeros are the next start code's `trailing_zero_8bits`.
fn trim_trailing_zeros(nal: &[u8]) -> &[u8] {
    let end = nal.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    &nal[..end]
}

fn boxed(out: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    body(out);
    #[allow(clippy::cast_possible_truncation)]
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

/// Append a full box (body starts with version and flags).
fn full_boxed(out: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32, body: impl FnOnce(&mut Vec<u8>)) {
    boxed(out, kind, |b| {
        b.extend_from_slice(&((u32::from(version) << 24) | flags).to_be_bytes());
        body(b);
    });
}

const IDENTITY_MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn u32s(b: &mut Vec<u8>, vals: &[u32]) {
    for v in vals {
        b.extend_from_slice(&v.to_be_bytes());
    }
}

fn times(b: &mut Vec<u8>, v1: bool, created: u64, timescale: u32, duration: u64) {
    if v1 {
        b.extend_from_slice(&created.to_be_bytes());
        b.extend_from_slice(&created.to_be_bytes());
        b.extend_from_slice(&timescale.to_be_bytes());
        b.extend_from_slice(&duration.to_be_bytes());
    } else {
        #[allow(clippy::cast_possible_truncation)]
        u32s(b, &[created as u32, created as u32, timescale, duration as u32]);
    }
}

fn moov(frames: &SceneFrames, params: &AvcParameterSets, sizes: &[u32], offsets: &[u64], t0: f64, max_32: u64) -> Vec<u8> {
    let durations = frames.durations();
    let total: u64 = frames.frames.last().map_or(0, |f| f.pts) + durations.last().copied().unwrap_or(0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let created = (t0 + MP4_EPOCH_OFFSET_S).max(0.0) as u64;
    let v1 = total > u64::from(u32::MAX) || created > u64::from(u32::MAX);
    #[allow(clippy::cast_possible_truncation)]
    let timescale = TIMESCALE as u32;
    #[allow(clippy::cast_possible_truncation)]
    let (w, h) = (params.width as u16, params.height as u16);

    let mut out = Vec::with_capacity(sizes.len() * 16 + 1024);
    boxed(&mut out, b"moov", |moov| {
        full_boxed(moov, b"mvhd", u8::from(v1), 0, |b| {
            times(b, v1, created, timescale, total);
            u32s(b, &[0x0001_0000]); // rate 1.0
            b.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
            b.extend_from_slice(&[0; 10]);
            u32s(b, &IDENTITY_MATRIX);
            b.extend_from_slice(&[0; 24]);
            u32s(b, &[2]); // next track id
        });
        boxed(moov, b"trak", |trak| {
            full_boxed(trak, b"tkhd", u8::from(v1), 0x3, |b| {
                if v1 {
                    b.extend_from_slice(&created.to_be_bytes());
                    b.extend_from_slice(&created.to_be_bytes());
                    u32s(b, &[1, 0]);
                    b.extend_from_slice(&total.to_be_bytes());
                } else {
                    #[allow(clippy::cast_possible_truncation)]
                    u32s(b, &[created as u32, created as u32, 1, 0, total as u32]);
                }
                b.extend_from_slice(&[0; 8]);
                b.extend_from_slice(&[0; 8]); // layer, alternate group, volume, reserved
                u32s(b, &IDENTITY_MATRIX);
                u32s(b, &[u32::from(w) << 16, u32::from(h) << 16]);
            });
            boxed(trak, b"mdia", |mdia| {
                full_boxed(mdia, b"mdhd", u8::from(v1), 0, |b| {
                    times(b, v1, created, timescale, total);
                    b.extend_from_slice(&0x55C4u16.to_be_bytes()); // "und"
                    b.extend_from_slice(&[0; 2]);
                });
                full_boxed(mdia, b"hdlr", 0, 0, |b| {
                    u32s(b, &[0]);
                    b.extend_from_slice(b"vide");
                    b.extend_from_slice(&[0; 12]);
                    b.extend_from_slice(b"VideoHandler\0");
                });
                boxed(mdia, b"minf", |minf| {
                    full_boxed(minf, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8]));
                    boxed(minf, b"dinf", |dinf| {
                        full_boxed(dinf, b"dref", 0, 0, |b| {
                            u32s(b, &[1]);
                            full_boxed(b, b"url ", 0, 1, |_| {});
                        });
                    });
                    boxed(minf, b"stbl", |stbl| sample_table(stbl, frames, params, &durations, sizes, offsets, max_32, w, h));
                });
            });
        });
    });
    out
}

#[allow(clippy::too_many_arguments)]
fn sample_table(
    stbl: &mut Vec<u8>,
    frames: &SceneFrames,
    params: &AvcParameterSets,
    durations: &[u64],
    sizes: &[u32],
    offsets: &[u64],
    max_32: u64,
    w: u16,
    h: u16,
) {
    #[allow(clippy::cast_possible_truncation)]
    let n = sizes.len() as u32;
    full_boxed(stbl, b"stsd", 0, 0, |b| {
        u32s(b, &[1]);
        boxed(b, b"avc1", |e| {
            e.extend_from_slice(&[0; 6]);
            e.extend_from_slice(&1u16.to_be_bytes()); // data reference index
            e.extend_from_slice(&[0; 16]);
            e.extend_from_slice(&w.to_be_bytes());
            e.extend_from_slice(&h.to_be_bytes());
            u32s(e, &[0x0048_0000, 0x0048_0000, 0]); // 72 dpi, reserved
            e.extend_from_slice(&1u16.to_be_bytes()); // one frame per sample
            let mut name = [0u8; 32];
            let label = b"GazeDeck H.264";
            #[allow(clippy::cast_possible_truncation)]
            {
                name[0] = label.len() as u8;
            }
            name[1..=label.len()].copy_from_slice(label);
            e.extend_from_slice(&name);
            e.extend_from_slice(&0x0018u16.to_be_bytes());
            e.extend_from_slice(&(-1i16).to_be_bytes());
            boxed(e, b"avcC", |c| c.extend_from_slice(&params.avcc()));
        });
    });
    // Run-length deltas: a steady camera writes a handful of entries.
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durations {
        #[allow(clippy::cast_possible_truncation)]
        let d = d.min(u64::from(u32::MAX)) as u32;
        match runs.last_mut() {
            Some((count, delta)) if *delta == d => *count += 1,
            _ => runs.push((1, d)),
        }
    }
    full_boxed(stbl, b"stts", 0, 0, |b| {
        #[allow(clippy::cast_possible_truncation)]
        u32s(b, &[runs.len() as u32]);
        for (count, delta) in &runs {
            u32s(b, &[*count, *delta]);
        }
    });
    let sync: Vec<u32> = frames
        .frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.keyframe)
        .map(|(i, _)| {
            #[allow(clippy::cast_possible_truncation)]
            let k = i as u32 + 1;
            k
        })
        .collect();
    full_boxed(stbl, b"stss", 0, 0, |b| {
        #[allow(clippy::cast_possible_truncation)]
        u32s(b, &[sync.len() as u32]);
        u32s(b, &sync);
    });
    full_boxed(stbl, b"stsc", 0, 0, |b| u32s(b, &[1, 1, 1, 1]));
    full_boxed(stbl, b"stsz", 0, 0, |b| {
        u32s(b, &[0, n]);
        u32s(b, sizes);
    });
    if offsets.last().is_some_and(|&o| o > max_32) {
        full_boxed(stbl, b"co64", 0, 0, |b| {
            u32s(b, &[n]);
            for o in offsets {
                b.extend_from_slice(&o.to_be_bytes());
            }
        });
    } else {
        full_boxed(stbl, b"stco", 0, 0, |b| {
            u32s(b, &[n]);
            for &o in offsets {
                #[allow(clippy::cast_possible_truncation)]
                u32s(b, &[o as u32]);
            }
        });
    }
}
