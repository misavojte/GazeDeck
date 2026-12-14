//! `DeviceIntegrity`: what `Recording::stop` hands back about one device, each field its footer
//! value.

use serde::Serialize;

/// One device's footer `integrity` as clients need it when a recording closes. Every field is the
/// footer.json value (no second formula).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct DeviceIntegrity {
    pub device_id: u32,
    pub label: String,
    pub complete: bool,
    pub io_failures: u64,
    /// Streams whose close failed, cut short at stop.
    pub truncated_streams: Vec<String>,
    pub writer_panicked: bool,
    /// Sum of footer `channel_overflow_drops`, `gaze_queue_drops`, `pump_shed_packets`,
    /// `raw_nal_drops`: the drop counters that clear `complete`.
    pub lost_before_writing: u64,
}

/// The one sum `Recording::stop` writes and `RecordingIntegrity::from_footer` reads back, so a
/// fifth counter cannot join one and not the other.
pub(super) fn lost_before_writing(channel_overflow: u64, gaze_queue: u64, pump_shed: u64, raw_nal: u64) -> u64 {
    channel_overflow.saturating_add(gaze_queue).saturating_add(pump_shed).saturating_add(raw_nal)
}

impl DeviceIntegrity {
    /// `{name}: {causes}`, the one sentence of an incomplete device; `name` lets the listing use the manifest's name.
    #[must_use]
    pub fn problem(&self, name: &str) -> String {
        format!("{name}: {}", self.causes().join(", "))
    }

    /// Every cause that clears `complete`, in the order an analyst checks them. A disk failure is
    /// never blamed on network or tracker; a cause no field names points to the footer.
    pub(super) fn causes(&self) -> Vec<String> {
        // Sentences name streams as an analyst knows them; footer `truncated_streams` keeps file names.
        if self.complete {
            return Vec::new();
        }
        let mut causes = Vec::new();
        let n = self.io_failures;
        if n > 0 {
            causes.push(format!("{} disk write{} failed", group_digits(n), plural(n)));
        }
        for stream in &self.truncated_streams {
            causes.push(format!("{} cut short when closing", stream_words(stream)));
        }
        if self.writer_panicked {
            causes.push("recording writer stopped".to_string());
        }
        if self.lost_before_writing > 0 {
            causes.push("data lost before writing".to_string());
        }
        if causes.is_empty() {
            causes.push("incomplete (see footer.json integrity)".to_string());
        }
        causes
    }
}

pub(super) fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Comma every three digits, whatever the locale: script output must be stable.
pub(super) fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A recorded file's name as stream words; unknown names verbatim.
fn stream_words(file: &str) -> &str {
    use crate::recording_format::{GAZES_FILE, POSES_FILE, VIDEO_INDEX_FILE};
    match file {
        GAZES_FILE => "gaze rows",
        POSES_FILE => "surface pose rows",
        VIDEO_INDEX_FILE => "video index",
        // `video.{ext}`: the extension follows the codec.
        f if f.starts_with("video.") => "scene video",
        f => f,
    }
}
