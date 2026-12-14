//! `AvcParameterSets`: the SPS and PPS an exported video starts from, and the `avcC` box carrying them (ISO/IEC 14496-15 5.3.3).

use h264_reader::nal::sps::{ChromaFormat, SeqParameterSet};
use h264_reader::rbsp::{decode_nal, BitRead, BitReader};

use super::export_failure::ExportFailure;

pub(crate) const NAL_SLICE: u8 = 1;
pub(crate) const NAL_IDR: u8 = 5;
pub(crate) const NAL_SPS: u8 = 7;
pub(crate) const NAL_PPS: u8 = 8;

/// One SPS and one PPS (NAL header included) and the coded frame size.
#[derive(Debug, Clone, PartialEq)]
pub struct AvcParameterSets {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// `(chroma_format_idc, bit_depth_luma_minus8, bit_depth_chroma_minus8)`, for High and above.
    high_profile_fields: Option<(u8, u8, u8)>,
}

impl AvcParameterSets {
    /// # Errors
    ///
    /// When the SPS does not parse or names no frame size.
    pub fn new(sps: &[u8], pps: &[u8]) -> Result<Self, ExportFailure> {
        let bad = |why: String| ExportFailure::Refused(format!("the scene video's sequence parameter set does not parse: {why}"));
        if sps.len() < 4 || pps.is_empty() {
            return Err(bad("too short".into()));
        }
        let rbsp = decode_nal(sps).map_err(|e| bad(e.to_string()))?;
        let parsed = SeqParameterSet::from_bits(BitReader::new(&rbsp[..])).map_err(|e| bad(format!("{e:?}")))?;
        let (width, height) = parsed.pixel_dimensions().map_err(|e| bad(format!("{e:?}")))?;
        let profile = sps[1];
        let high_profile_fields = matches!(profile, 100 | 110 | 122 | 144).then(|| {
            let c = &parsed.chroma_info;
            let idc = match c.chroma_format {
                ChromaFormat::Monochrome => 0,
                ChromaFormat::YUV420 | ChromaFormat::Invalid(_) => 1,
                ChromaFormat::YUV422 => 2,
                ChromaFormat::YUV444 => 3,
            };
            (idc, c.bit_depth_luma_minus8, c.bit_depth_chroma_minus8)
        });
        Ok(Self { sps: sps.to_vec(), pps: pps.to_vec(), width, height, high_profile_fields })
    }

    /// `AVCDecoderConfigurationRecord`, 4-byte NAL lengths.
    #[must_use]
    pub fn avcc(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.sps.len() + self.pps.len() + 16);
        out.push(1); // configurationVersion
        out.extend_from_slice(&self.sps[1..4]); // profile, compatibility, level
        out.push(0xFC | 3); // lengthSizeMinusOne = 3
        out.push(0xE0 | 1); // one SPS
        #[allow(clippy::cast_possible_truncation)]
        out.extend_from_slice(&(self.sps.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.sps);
        out.push(1); // one PPS
        #[allow(clippy::cast_possible_truncation)]
        out.extend_from_slice(&(self.pps.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.pps);
        if let Some((chroma, luma, chroma_depth)) = self.high_profile_fields {
            out.push(0xFC | chroma);
            out.push(0xF8 | luma);
            out.push(0xF8 | chroma_depth);
            out.push(0); // no SPS extensions
        }
        out
    }
}

/// A slice's `slice_type % 5` (0 P, 1 B, 2 I, 3 SP, 4 SI) from its header; `None` for a non-slice or unparsable header.
#[must_use]
pub fn slice_kind(nal: &[u8]) -> Option<u32> {
    let kind = nal.first()? & 0x1F;
    if kind != NAL_SLICE && kind != NAL_IDR {
        return None;
    }
    // Two exp-Golomb fields fit in the first bytes; decoding the whole slice would copy it.
    let head = &nal[..nal.len().min(24)];
    let rbsp = decode_nal(head).ok()?;
    let mut r = BitReader::new(&rbsp[..]);
    r.read_ue("first_mb_in_slice").ok()?;
    r.read_ue("slice_type").ok().map(|t| t % 5)
}
