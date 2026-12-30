//! Convert a WebView2 snapshot into the existing add-on's fixed RGBA packet.
//! No paths, game handles, or dynamic libraries cross this interface.
use std::io::{self, Cursor};

pub const WIDTH: u32 = 534;
pub const MAX_HEIGHT: u32 = 1600;
const HEADER: usize = 24;
const FRAME_MAGIC: u32 = 0x31464c44;
const MAX_ENCODED: usize = 4 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid panel snapshot")
}

pub fn packet(bytes: &[u8], sequence: u32) -> io::Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_ENCODED {
        return Err(invalid());
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 16 * 1024 * 1024,
    });
    let mut reader = decoder.read_info().map_err(|_| invalid())?;
    let info = reader.info();
    let height = info.height;
    if info.width != WIDTH
        || !(1..=MAX_HEIGHT).contains(&height)
        || info.bit_depth != png::BitDepth::Eight
        || info.animation_control.is_some()
        || !matches!(info.color_type, png::ColorType::Rgb | png::ColorType::Rgba)
    {
        return Err(invalid());
    }
    let length = WIDTH * height * 4;
    let mut packet = vec![0; HEADER + length as usize];
    for (field, value) in packet[..HEADER].as_chunks_mut::<4>().0.iter_mut().zip([
        FRAME_MAGIC,
        1,
        sequence,
        WIDTH,
        height,
        length,
    ]) {
        *field = value.to_le_bytes();
    }
    let rgba = &mut packet[HEADER..];
    let out = reader.next_frame(rgba).map_err(|_| invalid())?;
    if out.color_type == png::ColorType::Rgb {
        // Expand backwards so that the unread RGB prefix is never overwritten.
        for i in (0..(WIDTH * height) as usize).rev() {
            rgba.copy_within(3 * i..3 * i + 3, 4 * i);
            rgba[4 * i + 3] = 255;
        }
    }
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(width: u32, height: u32, color: png::ColorType) -> Vec<u8> {
        let mut result = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut result, width, height);
            enc.set_color(color);
            let mut writer = enc.write_header().unwrap();
            let data: Vec<u8> = (0..width as usize * height as usize * color.samples())
                .map(|i| i as u8)
                .collect();
            writer.write_image_data(&data).unwrap();
        }
        result
    }
    #[test]
    fn panel_packets_preserve_color_alpha_and_sequence() {
        let output = packet(&snapshot(WIDTH, 2, png::ColorType::Rgba), 91).unwrap();
        assert_eq!(output.len(), HEADER + 2 * WIDTH as usize * 4);
        assert_eq!(&output[8..12], &91u32.to_le_bytes());
        assert_eq!(&output[HEADER..HEADER + 8], &[0, 1, 2, 3, 4, 5, 6, 7]);
        let rgb = packet(&snapshot(WIDTH, 2, png::ColorType::Rgb), 0).unwrap();
        assert_eq!(&rgb[HEADER..HEADER + 8], &[0, 1, 2, 255, 3, 4, 5, 255]);
    }
    #[test]
    fn rejects_bad_dimensions_or_malformed_input() {
        assert!(packet(&snapshot(14, 2, png::ColorType::Rgba), 1).is_err());
        assert!(packet(&snapshot(WIDTH, 2, png::ColorType::Grayscale), 1).is_err());
        assert!(packet(&[1; 64], 1).is_err());
    }
}
