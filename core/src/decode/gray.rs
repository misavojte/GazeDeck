//! The one stride-aware luma-plane copy. Chroma is never copied, and on libavcodec never reconstructed (`flags +gray`).

use openh264::formats::YUVSource;

use crate::decode::frame_pool::{FramePool, PooledBuffer};

/// Copy a `w x h` luma plane with row pitch `stride` out of `src` into a pooled buffer behind the 4-byte `[w:u16 LE][h:u16 LE]` header `frame_ws` puts on the wire. Rows the source cannot supply are skipped, never invented. No allocation in steady state. The single luma extractor for every decoder.
pub fn gray_rows_into_pool(
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    pool: &FramePool,
) -> (PooledBuffer, u32, u32) {
    let needed = 4 + w * h;

    let mut pooled = pool.acquire(needed);
    let buf = pooled.data.as_mut().expect("pooled buffer data");
    buf[0..2].copy_from_slice(&(w as u16).to_le_bytes());
    buf[2..4].copy_from_slice(&(h as u16).to_le_bytes());

    if stride == w && src.len() >= w * h {
        buf.extend_from_slice(&src[..w * h]);
    } else {
        for row in 0..h {
            let start = row * stride;
            let end = start + w;
            if end <= src.len() {
                buf.extend_from_slice(&src[start..end]);
            }
        }
    }

    (pooled, w as u32, h as u32)
}

/// Extract the Y plane of an openh264 picture into a pooled buffer.
pub fn extract_gray_into_pool(
    yuv: &impl YUVSource,
    pool: &FramePool,
) -> (PooledBuffer, u32, u32) {
    let (w, h) = yuv.dimensions();
    let (y_stride, _, _) = yuv.strides();
    gray_rows_into_pool(yuv.y(), w, h, y_stride, pool)
}


/// Extract the Y plane of a decoded YUV frame into an unpooled `Vec<u8>`.
pub fn extract_gray_from_yuv(yuv: &impl YUVSource) -> (Vec<u8>, u32, u32) {
    let (w, h) = yuv.dimensions();
    let (y_stride, _, _) = yuv.strides();
    let y_src = yuv.y();

    let gray = if y_stride == w {
        y_src[..w * h].to_vec()
    } else {
        let mut buf = Vec::with_capacity(w * h);
        for row in 0..h {
            let start = row * y_stride;
            let end = start + w;
            if end <= y_src.len() {
                buf.extend_from_slice(&y_src[start..end]);
            }
        }
        buf
    };

    (gray, w as u32, h as u32)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pool_recycles_buffer_on_drop() {
        let pool = FramePool::new(4);
        assert_eq!(pool.len(), 0);

        {
            let mut buf = pool.acquire(1024);
            assert_eq!(buf.len(), 0);
            assert!(buf.data.as_ref().unwrap().capacity() >= 1024);
            buf.data.as_mut().unwrap().extend_from_slice(&[42u8; 100]);
            assert_eq!(buf.len(), 100);
        }

        assert_eq!(pool.len(), 1);

        let buf2 = pool.acquire(512);
        assert_eq!(buf2.len(), 0);
        assert_eq!(pool.len(), 0);
    }
}

