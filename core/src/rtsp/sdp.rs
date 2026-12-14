//! `MediaInfo`, `parse_sdp`, control-URI resolution: the SDP description of the media streams.

use super::transport::*;

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub media_id: usize,
    /// `"video"` or `"application"`
    pub media_type: String,
    /// e.g. `"H264"`, `"com.pupillabs.gaze1"`, `"x-pupil-imu"`
    pub encoding: String,
    /// RTP clock rate (90000 for video, 200 for gaze/IMU typically)
    pub clock_rate: u32,
    /// RTP payload type of the `a=rtpmap:` the encoding came from; `None` if unparsed.
    pub payload_type: Option<u8>,
    /// SDP `a=control:` value (relative or absolute URL)
    pub control: String,
    /// Base64-encoded SPS/PPS from `a=fmtp:` sprop-parameter-sets (H.264 only)
    pub sprop_parameter_sets: Vec<String>,
}

/// True for a media type `setup_all` will SETUP. Shared by the emptiness check in `describe_url` and the SETUP loop so they cannot disagree.
pub(super) fn is_streamable_media(media_type: &str) -> bool {
    media_type != "audio"
}

/// Absolute-URI test: a `:` before any `/` (live555's `isAbsoluteURL`); `starts_with("rtsp://")` misses `rtsps://` and case variants (RFC 3986 §3.1).
pub(super) fn is_absolute_uri(s: &str) -> bool {
    match (s.find(':'), s.find('/')) {
        (Some(colon), Some(slash)) => colon < slash,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Base URI that media-level `a=control:` values are relative to. Precedence RFC 7826 App. D.1.1: `Content-Base`, then `Content-Location`, then the DESCRIBE Request-URI; headers count only when absolute (§18.14). An absolute session-level `a=control:` outranks all three (GStreamer's order, broader deployment evidence). Moot for the Neon (one media per endpoint) and the G3 (a GStreamer-style server writes session control `*`).
pub(super) fn resolve_session_base(
    headers: &str,
    request_url: &str,
    session_control: Option<&str>,
) -> String {
    if let Some(control) = session_control {
        let control = control.trim();
        if control != "*" && is_absolute_uri(control) {
            return control.to_string();
        }
    }
    for name in ["Content-Base", "Content-Location"] {
        if let Some(value) = extract_header(headers, name) {
            let value = value.trim();
            if is_absolute_uri(value) {
                return value.to_string();
            }
        }
    }
    request_url.to_string()
}

/// Combine the session base URI with a media-level `a=control:`.
/// **String concatenation, not RFC 3986 resolution, deliberately**: for a query-bearing base, `url::Url::join` would turn the Neon's `rtsp://host:8086/?camera=world` + `streamid=0` into `rtsp://host:8086/streamid=0`, destroying the sensor selection. Retina, live555, FFmpeg and GStreamer all concatenate.
/// `*` inherits the entire base URI; an empty control is also the base (single-stream presentation, the Neon's per-sensor case). A synthesised `stream={id}` would be a fabricated control path, banned like a guessed timestamp.
pub(crate) fn resolve_control(base: &str, control: &str) -> String {
    let control = control.trim();
    if control.is_empty() || control == "*" {
        return base.to_string();
    }
    if is_absolute_uri(control) {
        return control.to_string();
    }
    // No known firmware emits a relative control against a query-bearing base, so this shape is unverified; one log line per connect makes a bogus "stream silent" diagnosable.
    if base.contains('?') {
        log::warn!(
            "[rtsp] relative a=control:{control} concatenated onto a query-bearing base \
             {base}; no known firmware emits this shape; check the resulting URL if \
             SETUP fails"
        );
    }
    if base.ends_with('/') || control.starts_with('/') {
        format!("{base}{control}")
    } else {
        format!("{base}/{control}")
    }
}

/// One parsed SDP body.
pub(crate) struct ParsedSdp {
    pub(crate) media: Vec<MediaInfo>,
    /// Session-level `a=control:` before the first `m=` line: RFC 7826 D.1.1's aggregate URI.
    pub(super) session_control: Option<String>,
}

pub(crate) fn parse_sdp(sdp: &str) -> ParsedSdp {
    let mut media = Vec::new();
    let mut session_control: Option<String> = None;
    let mut current_media: Option<String> = None;
    let mut current_encoding = String::new();
    let mut current_clock_rate: u32 = 90000;
    let mut current_control = String::new();
    // RTP payload type from this media's `a=rtpmap:`, to match the `<format>` of an `a=fmtp:` (RFC 4566 §6: at most one fmtp per format).
    let mut current_pt = String::new();
    let mut current_sprop = Vec::<String>::new();

    let flush_media = |out: &mut Vec<MediaInfo>,
                       media_type: &str,
                       encoding: &str,
                       clock_rate: u32,
                       pt: &str,
                       control: &str,
                       sprop: &[String]| {
        if !encoding.is_empty() {
            let id = out.len();
            out.push(MediaInfo {
                media_id: id,
                media_type: media_type.to_string(),
                encoding: encoding.to_string(),
                clock_rate,
                payload_type: pt.parse().ok(),
                // Empty means no media-level control: `resolve_control` reads it as the base URI (RFC 2326 §C.3).
                control: control.to_string(),
                sprop_parameter_sets: sprop.to_vec(),
            });
        }
    };

    for line in sdp.lines() {
        let line = line.trim();

        if let Some(rest) = line.strip_prefix("m=") {
            if let Some(ref media_type) = current_media {
                flush_media(&mut media, media_type, &current_encoding, current_clock_rate, &current_pt, &current_control, &current_sprop);
            }

            let media_type = rest.split_whitespace().next().unwrap_or("").to_string();
            current_media = Some(media_type);
            current_encoding.clear();
            current_control.clear();
            current_pt.clear();
            current_clock_rate = 90000;
            current_sprop.clear();
        } else if let Some(rest) = line.strip_prefix("a=rtpmap:") {
            let mut fields = rest.split_whitespace();
            let pt = fields.next().unwrap_or("");
            if let Some(enc_part) = fields.next() {
                current_pt = pt.to_string();
                let parts: Vec<&str> = enc_part.split('/').collect();
                current_encoding = parts.first().unwrap_or(&"").to_string();
                current_clock_rate = parts
                    .get(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(90000);
            }
        } else if let Some(rest) = line.strip_prefix("a=control:") {
            if current_media.is_none() {
                session_control = Some(rest.trim().to_string());
            } else {
                current_control = rest.trim().to_string();
            }
        } else if let Some(rest) = line.strip_prefix("a=fmtp:") {
            // `a=fmtp:<format> <format-specific parameters>` (RFC 4566 §6). Split at the first whitespace only: `att-value` admits SPACE and RFC 6184 parameters are `"; "`-separated; splitting at every whitespace lost `sprop-parameter-sets`, giving gaze but never a pose (in-stream SPS/PPS arrive only at stream start, before the first SR anchors the clock).
            if let Some((pt, params)) = rest.split_once(|c: char| c.is_ascii_whitespace()) {
                // An fmtp for another format in this media section is not ours. A payload type with no `a=rtpmap:` yet is accepted: SDP does not fix attribute order and each vendor media section has one format.
                if current_pt.is_empty() || pt.trim() == current_pt {
                    for segment in params.trim_start().split(';') {
                        // First `=` only: base64 padding puts `=` inside the value. A segment with no `=` is skipped: a trailing `;` makes one, and so does the `DecoderTag=h3c-v3 RTCP=0` form.
                        let Some((key, value)) = segment.split_once('=') else {
                            continue;
                        };
                        // Names are case-insensitive (RFC 4855 §3, RFC 2045 §5.1; hardware ships `SizeLength`, `DecoderTag`). The value is case-sensitive: folding destroys the base64.
                        if key.trim().eq_ignore_ascii_case("sprop-parameter-sets") {
                            current_sprop = value
                                .trim()
                                .split(',')
                                // Trim each NAL: `<SPS>, <PPS>` occurs in the wild and a leading space fails base64 decoding, silently dropping the PPS.
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                        }
                    }
                }
            }
        }
    }

    if let Some(ref media_type) = current_media {
        flush_media(&mut media, media_type, &current_encoding, current_clock_rate, &current_pt, &current_control, &current_sprop);
    }

    ParsedSdp { media, session_control }
}
