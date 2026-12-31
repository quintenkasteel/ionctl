use crate::protocol as p;
use anyhow::{Result, ensure};
use font8x8::{BASIC_FONTS, UnicodeFonts};
use image::{DynamicImage, Rgb, RgbImage, imageops::FilterType};
use std::{fs, path::Path};

/// Fit into a black square, rotate clockwise in screen coordinates with bilinear
/// resampling. Rotation is independent of the hardware's quarter-turn setting.
pub fn render(source: &DynamicImage, angle: f64) -> Result<RgbImage> {
    ensure!(angle.is_finite(), "rotation must be finite");
    let rgba = source
        .resize(p::WIDTH, p::HEIGHT, FilterType::Lanczos3)
        .to_rgba8();
    let mut base = RgbImage::new(p::WIDTH, p::HEIGHT);
    let dx = (p::WIDTH - rgba.width()) / 2;
    let dy = (p::HEIGHT - rgba.height()) / 2;
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px[3]);
        base.put_pixel(
            x + dx,
            y + dy,
            Rgb([0, 1, 2].map(|i| (u16::from(px[i]) * a / 255) as u8)),
        );
    }
    let radians = angle.rem_euclid(360.0).to_radians();
    let (sin, cos) = radians.sin_cos();
    let center = (p::WIDTH as f64 - 1.0) / 2.0;
    let mut out = RgbImage::new(p::WIDTH, p::HEIGHT);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let (x, y) = (x as f64 - center, y as f64 - center);
        let (sx, sy) = (cos * x + sin * y + center, -sin * x + cos * y + center);
        if sx >= -1e-8
            && sy >= -1e-8
            && sx <= p::WIDTH as f64 - 1.0 + 1e-8
            && sy <= p::HEIGHT as f64 - 1.0 + 1e-8
        {
            let sx = sx.clamp(0.0, p::WIDTH as f64 - 1.0);
            let sy = sy.clamp(0.0, p::HEIGHT as f64 - 1.0);
            let (x0, y0) = (sx.floor() as u32, sy.floor() as u32);
            let (x1, y1) = ((x0 + 1).min(p::WIDTH - 1), (y0 + 1).min(p::HEIGHT - 1));
            let (fx, fy) = (sx - x0 as f64, sy - y0 as f64);
            *px = Rgb([0, 1, 2].map(|i| {
                let top = base.get_pixel(x0, y0)[i] as f64 * (1.0 - fx)
                    + base.get_pixel(x1, y0)[i] as f64 * fx;
                let bottom = base.get_pixel(x0, y1)[i] as f64 * (1.0 - fx)
                    + base.get_pixel(x1, y1)[i] as f64 * fx;
                (top * (1.0 - fy) + bottom * fy).round() as u8
            }));
        }
    }
    Ok(out)
}
pub fn encode(image: &RgbImage) -> Result<Vec<u8>> {
    ensure!(
        image.dimensions() == (p::WIDTH, p::HEIGHT),
        "wrong frame dimensions"
    );
    Ok(image
        .pixels()
        .flat_map(|px| p::rgb565(px[0], px[1], px[2]))
        .collect())
}
fn label(img: &mut RgbImage, text: &str, y: u32, scale: u32, color: Rgb<u8>) {
    let width = text.chars().count() as u32 * 8 * scale;
    let origin = p::WIDTH.saturating_sub(width) / 2;
    for (i, c) in text.chars().enumerate() {
        if let Some(glyph) = BASIC_FONTS.get(c) {
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..8 {
                    if bits & (1 << col) != 0 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let x = origin + (i as u32 * 8 + col) * scale + dx;
                                let y = y + row as u32 * scale + dy;
                                if x < p::WIDTH && y < p::HEIGHT {
                                    img.put_pixel(x, y, color);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
fn temp(path: Option<&Path>) -> Option<f64> {
    fs::read_to_string(path?)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n / 1000.0)
}
pub fn sensor(kind: &str) -> Option<std::path::PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        let path = entry.path();
        let name = fs::read_to_string(path.join("name"))
            .ok()
            .unwrap_or_default();
        if (kind == "cpu" && matches!(name.trim(), "coretemp" | "k10temp"))
            || (kind == "gpu" && name.trim() == "amdgpu")
        {
            for item in fs::read_dir(&path).ok()?.flatten() {
                let filename = item.file_name();
                let filename = filename.to_string_lossy();
                if filename.starts_with("temp") && filename.ends_with("_label") {
                    let value = fs::read_to_string(item.path()).ok().unwrap_or_default();
                    if (kind == "cpu" && matches!(value.trim(), "Package id 0" | "Tctl"))
                        || (kind == "gpu" && value.trim() == "edge")
                    {
                        paths.push(path.join(filename.replace("_label", "_input")));
                    }
                }
            }
        }
    }
    // Multiple matching sensors are ambiguous; request explicit path.
    if paths.len() == 1 { paths.pop() } else { None }
}
pub fn dashboard(cpu: Option<&Path>, gpu: Option<&Path>) -> DynamicImage {
    let mut img = RgbImage::new(p::WIDTH, p::HEIGHT);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = ((x as f64 - 239.5).powi(2) + (y as f64 - 239.5).powi(2)).sqrt();
        *px = if (214.0..218.0).contains(&r) {
            Rgb([20, 140, 170])
        } else if r < 214.0 {
            Rgb([7, 15, 24])
        } else {
            Rgb([0, 0, 0])
        };
    }
    let cyan = Rgb([75, 220, 245]);
    let white = Rgb([235, 242, 250]);
    label(&mut img, "CPU TEMP", 75, 3, cyan);
    label(
        &mut img,
        &temp(cpu).map_or("N/A".into(), |v| format!("{v:.1} C")),
        115,
        7,
        white,
    );
    label(&mut img, "GPU TEMP", 220, 3, cyan);
    label(
        &mut img,
        &temp(gpu).map_or("N/A".into(), |v| format!("{v:.1} C")),
        260,
        7,
        white,
    );
    DynamicImage::ImageRgb8(img)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arbitrary_rotation() {
        let mut original = RgbImage::new(480, 480);
        original.put_pixel(240, 120, Rgb([255, 0, 0]));
        let d = DynamicImage::ImageRgb8(original.clone());
        assert_eq!(render(&d, 0.0).unwrap(), original);
        let r = render(&d, 90.0).unwrap();
        assert_eq!(*r.get_pixel(359, 240), Rgb([255, 0, 0]));
        assert_eq!(render(&d, 12.0).unwrap().dimensions(), (480, 480));
        assert!(render(&d, f64::NAN).is_err());
    }
    #[test]
    fn alpha_black() {
        let d = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            480,
            480,
            image::Rgba([255, 0, 0, 128]),
        ));
        let r = render(&d, 0.0).unwrap();
        assert_eq!(*r.get_pixel(1, 1), Rgb([128, 0, 0]));
        assert_eq!(encode(&r).unwrap().len(), p::FRAME_LEN);
    }
}
