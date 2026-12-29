//! GPU-visible video frame path.
//!
//! `libbloodmpv` exposes decoded frames as NV12 planes in CPU memory. [`Nv12Pool`]
//! copies them into IOSurface-backed, Metal-compatible `CVPixelBuffer`s that
//! GPUI's `surface()` element samples directly from Metal.
//!
//! Everything here must stay on the thread that owns the pool.

use anyhow::{Result, anyhow, bail};
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_video::pixel_buffer::{
    CVPixelBuffer, CVPixelBufferKeys, CVPixelBufferLockFlags,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use core_video::pixel_buffer_pool::CVPixelBufferPool;
use std::fmt;

fn pixel_buffer_pool(width: u32, height: u32) -> Result<CVPixelBufferPool> {
    let key = |key: CVPixelBufferKeys| CFString::from(key);
    let no_properties: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[]);
    let attributes = CFDictionary::from_CFType_pairs(&[
        (
            key(CVPixelBufferKeys::PixelFormatType),
            CFNumber::from(i64::from(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)).as_CFType(),
        ),
        (
            key(CVPixelBufferKeys::Width),
            CFNumber::from(i64::from(width)).as_CFType(),
        ),
        (
            key(CVPixelBufferKeys::Height),
            CFNumber::from(i64::from(height)).as_CFType(),
        ),
        // An (empty) IOSurface properties dictionary makes the buffers IOSurface-backed.
        (
            key(CVPixelBufferKeys::IOSurfaceProperties),
            no_properties.as_CFType(),
        ),
        (
            key(CVPixelBufferKeys::MetalCompatibility),
            CFBoolean::true_value().as_CFType(),
        ),
    ]);
    CVPixelBufferPool::new(None, Some(&attributes))
        .map_err(|code| anyhow!("CVPixelBufferPoolCreate failed ({code})"))
}

/// Unlocks a `CVPixelBuffer` when dropped.
struct BufferLock<'a> {
    buffer: &'a CVPixelBuffer,
    flags: CVPixelBufferLockFlags,
}

impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        let status = self.buffer.unlock_base_address(self.flags);
        if status != 0 {
            log::warn!("CVPixelBufferUnlockBaseAddress failed ({status})");
        }
    }
}

/// Pool of IOSurface-backed NV12 pixel buffers, recreated when the size changes.
#[derive(Default)]
pub struct Nv12Pool {
    size: (u32, u32),
    pool: Option<CVPixelBufferPool>,
}

impl fmt::Debug for Nv12Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Nv12Pool")
            .field("size", &self.size)
            .field("pool", &self.pool.is_some())
            .finish()
    }
}

impl Nv12Pool {
    /// Create an empty pool; the pixel buffer pool is allocated on first upload.
    pub fn new() -> Self {
        Self::default()
    }

    /// Copy an NV12 frame into a fresh IOSurface-backed `CVPixelBuffer`.
    pub fn upload_nv12(
        &mut self,
        width: u32,
        height: u32,
        y_plane: &[u8],
        y_stride: usize,
        uv_plane: &[u8],
        uv_stride: usize,
    ) -> Result<CVPixelBuffer> {
        if width == 0 || height == 0 {
            bail!("cannot upload a {width}x{height} frame");
        }
        if self.size != (width, height) || self.pool.is_none() {
            self.pool = Some(pixel_buffer_pool(width, height)?);
            self.size = (width, height);
        }
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| anyhow!("pixel buffer pool missing"))?;
        let buffer = pool
            .create_pixel_buffer()
            .map_err(|code| anyhow!("CVPixelBufferPoolCreatePixelBuffer failed ({code})"))?;
        let flags: CVPixelBufferLockFlags = 0;
        let locked = buffer.lock_base_address(flags);
        if locked != 0 {
            bail!("CVPixelBufferLockBaseAddress failed ({locked})");
        }
        let _guard = BufferLock {
            buffer: &buffer,
            flags,
        };
        copy_plane(&buffer, 0, 1, y_plane, y_stride, "Y")?;
        copy_plane(&buffer, 1, 2, uv_plane, uv_stride, "UV")?;
        drop(_guard);
        Ok(buffer)
    }
}

#[expect(unsafe_code, reason = "reads a locked CVPixelBuffer plane pointer")]
fn copy_plane(
    buffer: &CVPixelBuffer,
    plane_index: usize,
    bytes_per_pixel: usize,
    source: &[u8],
    source_stride: usize,
    name: &str,
) -> Result<()> {
    // `CVPixelBufferGetWidthOfPlane` returns samples per row, not bytes. For
    // NV12 plane 1 (interleaved CbCr), each sample is 2 bytes (`bytes_per_pixel = 2`).
    let row_bytes = buffer
        .get_width_of_plane(plane_index)
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| anyhow!("{name} row size overflow"))?;
    let height = buffer.get_height_of_plane(plane_index);
    let destination_stride = buffer.get_bytes_per_row_of_plane(plane_index);
    if destination_stride < row_bytes {
        bail!(
            "{name} destination stride {destination_stride} is smaller than row bytes {row_bytes}"
        );
    }
    if source_stride < row_bytes {
        bail!("{name} source stride {source_stride} is smaller than row bytes {row_bytes}");
    }
    let required = if height > 0 {
        let required = source_stride
            .checked_mul(height - 1)
            .and_then(|bytes| bytes.checked_add(row_bytes))
            .ok_or_else(|| anyhow!("{name} source size overflow"))?;
        if source.len() < required {
            bail!("{name} source has {} bytes, need {required}", source.len());
        }
        required
    } else {
        0
    };
    // SAFETY: the buffer is locked for the caller's scope, and the plane has
    // `height` rows of `destination_stride` bytes; rows are copied only within them.
    let base = unsafe { buffer.get_base_address_of_plane(plane_index) };
    if base.is_null() && height > 0 && row_bytes > 0 {
        bail!("{name} plane base address is null");
    }
    let base = base.cast::<u8>();
    if height > 0 && source_stride == destination_stride {
        // Matching strides let the whole plane move in one copy instead of
        // thousands of row-sized copies.
        let destination = unsafe { std::slice::from_raw_parts_mut(base, required) };
        destination.copy_from_slice(&source[..required]);
        return Ok(());
    }
    for row in 0..height {
        let start = row * source_stride;
        let source_row = source
            .get(start..start + row_bytes)
            .ok_or_else(|| anyhow!("{name} source row {row} is out of bounds"))?;
        // SAFETY: `base` is non-null and points at `height` rows of
        // `destination_stride` bytes while the buffer remains locked; `row_bytes <=
        // destination_stride`, and the row is inside the plane.
        let destination_row =
            unsafe { std::slice::from_raw_parts_mut(base.add(row * destination_stride), row_bytes) };
        destination_row.copy_from_slice(source_row);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_video::pixel_buffer::kCVPixelBufferLock_ReadOnly;

    #[test]
    #[expect(unsafe_code, reason = "reads locked CVPixelBuffer planes to verify upload")]
    fn upload_nv12_copies_full_chroma_width() {
        let (width, height) = (16usize, 8usize);
        let y_plane: Vec<u8> = (0..width * height).map(|i| (i % 251) as u8).collect();
        let uv_plane: Vec<u8> = (0..width * (height / 2))
            .map(|i| 40u8.wrapping_add((i % 180) as u8))
            .collect();

        let mut pool = Nv12Pool::new();
        let buffer = pool
            .upload_nv12(width as u32, height as u32, &y_plane, width, &uv_plane, width)
            .expect("upload_nv12 failed");

        assert_eq!(buffer.lock_base_address(kCVPixelBufferLock_ReadOnly), 0);
        let uv_stride = buffer.get_bytes_per_row_of_plane(1);
        let uv_height = buffer.get_height_of_plane(1);
        assert_eq!(uv_height, height / 2);
        let uv_base = unsafe { buffer.get_base_address_of_plane(1) }.cast::<u8>();
        assert!(!uv_base.is_null());
        for row in 0..uv_height {
            let dst_row =
                unsafe { std::slice::from_raw_parts(uv_base.add(row * uv_stride), width) };
            let src_row = &uv_plane[row * width..(row + 1) * width];
            assert_eq!(dst_row, src_row, "UV mismatch on row {row}");
        }
        assert_eq!(buffer.unlock_base_address(kCVPixelBufferLock_ReadOnly), 0);
    }
}
