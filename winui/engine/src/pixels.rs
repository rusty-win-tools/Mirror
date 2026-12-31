use anyhow::{Result, ensure};
use image::{ImageFormat, ImageReader, Limits};
use std::io::Cursor;

pub const MAX_JPEG: usize = 4 * 1024 * 1024;

pub struct ColorImage {
    pub size: [usize; 2],
    pub jpeg: Vec<u8>,
}

pub fn validate([w, h]: [usize; 2], len: usize) -> Result<()> {
    ensure!(
        w.min(h) > 0 && w.max(h) <= 1920 && w.min(h) <= 1080 && (4..=MAX_JPEG).contains(&len),
        "Invalid frame dimensions or payload length."
    );
    Ok(())
}

pub fn decode(jpeg: &[u8], size: [usize; 2]) -> Result<ColorImage> {
    validate(size, jpeg.len())?;
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(size[0] as u32);
    limits.max_image_height = Some(size[1] as u32);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode()?;
    ensure!(
        [decoded.width() as usize, decoded.height() as usize] == size,
        "JPEG dimensions do not match the frame header."
    );
    Ok(ColorImage {
        size,
        jpeg: jpeg.to_vec(),
    })
}
