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
fn font(bold: bool) -> Option<&'static fontdue::Font> {
    static BOLD: std::sync::OnceLock<Option<fontdue::Font>> = std::sync::OnceLock::new();
    if bold {
        return BOLD
            .get_or_init(|| {
                [
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
                    "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
                    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
                ]
                .iter()
                .find_map(|p| {
                    fontdue::Font::from_bytes(fs::read(p).ok()?, fontdue::FontSettings::default())
                        .ok()
                })
            })
            .as_ref()
            .or_else(|| font(false));
    }
    static FONT: std::sync::OnceLock<Option<fontdue::Font>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]
        .iter()
        .find_map(|p| {
            fontdue::Font::from_bytes(fs::read(p).ok()?, fontdue::FontSettings::default()).ok()
        })
    })
    .as_ref()
}
pub(crate) fn text(
    img: &mut RgbImage,
    value: &str,
    center: u32,
    baseline: u32,
    size: f32,
    max_width: f32,
    color: Rgb<u8>,
) {
    if let Some(font) = font(size >= 30.0) {
        let measure = |size| {
            value
                .chars()
                .map(|c| font.metrics(c, size).advance_width)
                .sum::<f32>()
        };
        let size = (size * (max_width / measure(size)).min(1.0)).max(8.0);
        let width = measure(size);
        let mut x = center as f32 - width / 2.0;
        for c in value.chars() {
            let (m, bitmap) = font.rasterize(c, size);
            let left = x.round() as i32 + m.xmin;
            let top = baseline as i32 - m.ymin - m.height as i32;
            for y in 0..m.height {
                for col in 0..m.width {
                    let px = left + col as i32;
                    let py = top + y as i32;
                    if px >= 0 && py >= 0 && px < 480 && py < 480 {
                        let a = bitmap[y * m.width + col] as u32;
                        let old = img.get_pixel_mut(px as u32, py as u32);
                        *old = Rgb([0, 1, 2].map(|i| {
                            ((old[i] as u32 * (255 - a) + color[i] as u32 * a) / 255) as u8
                        }));
                    }
                }
            }
            x += m.advance_width;
        }
    } else {
        let scale = (size / 8.0).round().max(1.0) as u32;
        let value = value.replace('°', " ").replace('—', "-");
        at(
            img,
            &value,
            center.saturating_sub(value.chars().count() as u32 * 8 * scale / 2),
            baseline.saturating_sub(8 * scale),
            scale,
            color,
        );
    }
}
pub fn temp(path: Option<&Path>) -> Option<f64> {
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
pub(crate) fn rect(img: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, color: Rgb<u8>) {
    for yy in y..(y + h).min(img.height()) {
        for xx in x..(x + w).min(img.width()) {
            img.put_pixel(xx, yy, color);
        }
    }
}
fn at(img: &mut RgbImage, text: &str, x: u32, y: u32, scale: u32, color: Rgb<u8>) {
    for (i, c) in text.chars().enumerate() {
        if let Some(glyph) = BASIC_FONTS.get(c) {
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..8 {
                    if bits & (1 << col) != 0 {
                        rect(
                            img,
                            x + (i as u32 * 8 + col) * scale,
                            y + row as u32 * scale,
                            scale,
                            scale,
                            color,
                        );
                    }
                }
            }
        }
    }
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
