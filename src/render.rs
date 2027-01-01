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
fn text(img: &mut RgbImage, value: &str, center: u32, baseline: u32, size: f32, color: Rgb<u8>) {
    if let Some(font) = font(size >= 30.0) {
        let measure = |size| {
            value
                .chars()
                .map(|c| font.metrics(c, size).advance_width)
                .sum::<f32>()
        };
        let max_width = if center == 240 { 350.0 } else { 162.0 };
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
#[derive(Debug, Default)]
struct Gpu {
    name: String,
    pci: String,
    temperature: Option<f64>,
    used: Option<u64>,
    total: Option<u64>,
    load: Option<u64>,
}
fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}
fn amd_gpus() -> Vec<Gpu> {
    let mut result = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let h = entry.path();
            if fs::read_to_string(h.join("name"))
                .unwrap_or_default()
                .trim()
                != "amdgpu"
            {
                continue;
            }
            let d = h.join("device");
            let pci = d
                .canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let total = number(&d.join("mem_info_vram_total"));
            let used = number(&d.join("mem_info_vram_used"));
            let name = fs::read_to_string(d.join("product_name"))
                .ok()
                .map(|n| n.trim().replace("AMD ", "").to_uppercase())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "AMD RADEON".into());
            result.push(Gpu {
                name,
                pci,
                temperature: temp(Some(&h.join("temp1_input"))),
                used,
                total,
                load: number(&d.join("gpu_busy_percent")),
            });
        }
    }
    result.sort_by(|a, b| a.pci.cmp(&b.pci));
    result
}
fn parse_nvidia(output: &str) -> Vec<Gpu> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split(',').map(str::trim).collect();
            if fields.len() != 6 {
                return None;
            }
            let mib = |s: &str| s.parse::<u64>().ok()?.checked_mul(1024 * 1024);
            Some(Gpu {
                name: fields[0]
                    .replace("NVIDIA GeForce ", "")
                    .replace("NVIDIA ", "")
                    .to_uppercase(),
                pci: fields[1].into(),
                temperature: fields[2].parse::<f64>().ok().filter(|v| v.is_finite()),
                used: mib(fields[3]),
                total: mib(fields[4]),
                load: fields[5].parse().ok(),
            })
        })
        .collect()
}
fn nvidia_gpus() -> Vec<Gpu> {
    // Use a bounded subprocess; missing drivers and unsupported metrics are nonfatal.
    let output = std::process::Command::new("/usr/bin/timeout")
        .args([
            "2s",
            "/usr/bin/nvidia-smi",
            "--query-gpu=name,pci.bus_id,temperature.gpu,memory.used,memory.total,utilization.gpu",
            "--format=csv,noheader,nounits",
        ])
        .output();
    match output {
        Ok(o) if o.status.success() => parse_nvidia(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}
fn rect(img: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, color: Rgb<u8>) {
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
fn memory(g: &Gpu) -> (String, Option<f64>) {
    match (g.used, g.total) {
        (Some(u), Some(t)) if t > 0 => (
            format!(
                "{:.1}/{:.1}G",
                u as f64 / 1073741824.0,
                t as f64 / 1073741824.0
            ),
            Some((u as f64 / t as f64).clamp(0.0, 1.0)),
        ),
        _ => ("N/A".into(), None),
    }
}
fn gpu_panel(img: &mut RgbImage, g: &Gpu, center: u32, accent: Rgb<u8>) {
    let white = Rgb([241, 245, 249]);
    let muted = Rgb([151, 168, 188]);
    let name: String = g
        .name
        .replace("GRAPHICS", "")
        .trim()
        .chars()
        .take(16)
        .collect();
    text(img, &name, center, 226, 16.0, accent);
    text(
        img,
        &g.temperature.map_or("—".into(), |v| format!("{v:.0}°C")),
        center,
        273,
        38.0,
        white,
    );
    let (mem, ratio) = memory(g);
    text(img, "VRAM", center, 296, 14.0, muted);
    text(img, &mem.replace('G', " GiB"), center, 319, 19.0, white);
    rect(img, center - 66, 333, 132, 6, Rgb([35, 48, 66]));
    if let Some(r) = ratio {
        rect(img, center - 66, 328, (132.0 * r).round() as u32, 5, accent);
    }
    text(
        img,
        &g.load.map_or("Load —".into(), |v| format!("Load {v}%")),
        center,
        364,
        15.0,
        muted,
    );
}
pub fn dashboard(cpu: Option<&Path>, gpu: Option<&Path>) -> DynamicImage {
    let mut gpus = amd_gpus();
    if let Some(path) = gpu {
        if let Some(g) = gpus.first_mut() {
            g.temperature = temp(Some(path));
        } else {
            gpus.push(Gpu {
                name: "GPU".into(),
                temperature: temp(Some(path)),
                ..Gpu::default()
            });
        }
    }
    let amd_count = gpus.len();
    gpus.extend(nvidia_gpus());
    dashboard_view(temp(cpu), &gpus, amd_count, false)
}

/// Offline sample with illustrative readings (not measurements).
pub fn dashboard_sample() -> DynamicImage {
    let gib = 1024 * 1024 * 1024;
    dashboard_view(
        Some(33.0),
        &[
            Gpu {
                name: "AMD RADEON".into(),
                temperature: Some(22.0),
                used: Some(8 * gib),
                total: Some(32 * gib),
                load: Some(12),
                ..Gpu::default()
            },
            Gpu {
                name: "RTX 3060".into(),
                temperature: Some(40.0),
                used: Some(1587 * 1024 * 1024),
                total: Some(12 * gib),
                load: Some(0),
                ..Gpu::default()
            },
        ],
        1,
        true,
    )
}
fn dashboard_view(
    cpu_temp: Option<f64>,
    gpus: &[Gpu],
    amd_count: usize,
    sample: bool,
) -> DynamicImage {
    let mut img = RgbImage::new(p::WIDTH, p::HEIGHT);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = ((x as f64 - 239.5).powi(2) + (y as f64 - 239.5).powi(2)).sqrt();
        let a = ((y as f64 - 239.5).atan2(x as f64 - 239.5).to_degrees() + 450.0) % 360.0;
        *px = if (222.0..225.0).contains(&r) && !(135.0..225.0).contains(&a) {
            Rgb([39, 85, 110])
        } else if r < 222.0 {
            let t = (1.0 - r / 222.0).max(0.0);
            Rgb([
                (8.0 + 9.0 * t) as u8,
                (13.0 + 15.0 * t) as u8,
                (22.0 + 24.0 * t) as u8,
            ])
        } else {
            Rgb([0, 0, 0])
        };
    }
    let cyan = Rgb([90, 210, 255]);
    let white = Rgb([241, 245, 249]);
    let muted = Rgb([151, 168, 188]);
    text(&mut img, "SYSTEM MONITOR", 240, 70, 18.0, muted);
    text(&mut img, "CPU PACKAGE", 240, 105, 18.0, cyan);
    text(
        &mut img,
        &cpu_temp.map_or("—".into(), |v| format!("{v:.0}°C")),
        240,
        171,
        66.0,
        white,
    );
    rect(&mut img, 85, 195, 310, 1, Rgb([35, 48, 66]));
    if gpus.is_empty() {
        text(&mut img, "No GPU metrics", 240, 275, 22.0, white);
    } else {
        let pages = gpus.len().div_ceil(2);
        let page = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / 5) as usize
            % pages;
        let count = (gpus.len() - page * 2).min(2);
        for (slot, g) in gpus.iter().enumerate().skip(page * 2).take(2) {
            gpu_panel(
                &mut img,
                g,
                if count == 1 {
                    240
                } else if slot % 2 == 0 {
                    150
                } else {
                    330
                },
                if slot < amd_count {
                    Rgb([89, 205, 255])
                } else {
                    Rgb([147, 171, 255])
                },
            );
        }
        if count == 2 {
            rect(&mut img, 239, 215, 1, 140, Rgb([35, 48, 66]));
        }
        if pages > 1 {
            text(
                &mut img,
                &format!("GPU {}/{}", page + 1, pages),
                240,
                382,
                13.0,
                muted,
            );
        }
    }
    text(
        &mut img,
        if sample {
            "ION  /  SAMPLE"
        } else {
            "ION  /  LIVE"
        },
        240,
        405,
        15.0,
        muted,
    );
    DynamicImage::ImageRgb8(img)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nvidia_csv_and_memory() {
        let g = parse_nvidia("NVIDIA GeForce RTX 3060, 00000000:08:00.0, 40, 1587, 12288, 0");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].temperature, Some(40.0));
        assert_eq!(g[0].total, Some(12 * 1073741824));
        assert_eq!(memory(&g[0]).0, "1.5/12.0G");
        assert!(parse_nvidia("invalid").is_empty());
        assert_eq!(memory(&Gpu::default()).1, None);
    }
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
