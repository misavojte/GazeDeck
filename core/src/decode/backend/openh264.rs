//! `Openh264Decoder`: the bundled per-NAL software decoder every platform has.

use super::super::stage::*;

/// Offline H.264 decoder over Annex B access units read back from a recorded `video.{ext}` (`video_index.jsonl.gz` gives byte range and device timestamp). Always openh264, off every latency path: no pool, gate or mailbox; allocates a `Vec` per frame. Feed units in file order from an IDR.
pub struct Openh264Decoder(::openh264::decoder::Decoder);

impl Openh264Decoder {
    pub fn new() -> Result<Self, String> {
        ::openh264::decoder::Decoder::new().map(Self).map_err(|e| e.to_string())
    }

    /// Feed one access unit, start codes included. `Ok(None)`: no picture (parameter sets alone, or still buffering).
    pub fn decode(&mut self, access_unit: &[u8]) -> Result<Option<GrayImage>, String> {
        match self.0.decode(access_unit) {
            Ok(Some(yuv)) => {
                let (data, width, height) = crate::decode::extract_gray_from_yuv(&yuv);
                Ok(Some(GrayImage { width, height, data }))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}
