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
            if fs::read_to_string(h.join("name")).unwrap_or_default().trim() != "amdgpu" {
                continue;
            }
            let d = h.join("device");
            let pci = d.canonicalize().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            let total = number(&d.join("mem_info_vram_total"));
            let used = number(&d.join("mem_info_vram_used"));
            let name = match fs::read_to_string(d.join("device")).unwrap_or_default().trim() {
                "0x7551" => "RADEON 7551",
                _ => "AMD RADEON",
            };
            result.push(Gpu { name: name.into(), pci, temperature: temp(Some(&h.join("temp1_input"))), used, total, load: number(&d.join("gpu_busy_percent")) });
        }
    }
    result.sort_by(|a,b| a.pci.cmp(&b.pci));
    result
}
fn parse_nvidia(output: &str) -> Vec<Gpu> {
    output.lines().filter_map(|line| {
        let fields: Vec<_> = line.split(',').map(str::trim).collect();
        if fields.len() != 6 { return None; }
        let mib = |s: &str| s.parse::<u64>().ok()?.checked_mul(1024 * 1024);
        Some(Gpu {
            name: fields[0].replace("NVIDIA GeForce ", "").replace("NVIDIA ", "").to_uppercase(),
            pci: fields[1].into(),
            temperature: fields[2].parse::<f64>().ok().filter(|v| v.is_finite()),
            used: mib(fields[3]), total: mib(fields[4]), load: fields[5].parse().ok(),
        })
    }).collect()
}
fn nvidia_gpus() -> Vec<Gpu> {
    // Use a bounded subprocess; missing drivers and unsupported metrics are nonfatal.
    let output = std::process::Command::new("/usr/bin/timeout")
        .args(["2s", "/usr/bin/nvidia-smi", "--query-gpu=name,pci.bus_id,temperature.gpu,memory.used,memory.total,utilization.gpu", "--format=csv,noheader,nounits"])
        .output();
    match output {
        Ok(o) if o.status.success() => parse_nvidia(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}
fn rect(img: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, color: Rgb<u8>) {
    for yy in y..(y+h).min(img.height()) {
        for xx in x..(x+w).min(img.width()) { img.put_pixel(xx, yy, color); }
    }
}
fn at(img: &mut RgbImage, text: &str, x: u32, y: u32, scale: u32, color: Rgb<u8>) {
    for (i,c) in text.chars().enumerate() {
        if let Some(glyph) = BASIC_FONTS.get(c) {
            for (row,bits) in glyph.iter().enumerate() {
                for col in 0..8 {
                    if bits & (1 << col) != 0 {
                        rect(img, x+(i as u32*8+col)*scale, y+row as u32*scale, scale, scale, color);
                    }
                }
            }
        }
    }
}
fn memory(g: &Gpu) -> (String, Option<f64>) {
    match (g.used,g.total) {
        (Some(u),Some(t)) if t > 0 => (format!("{:.1}/{:.1}G", u as f64/1073741824.0,t as f64/1073741824.0),Some((u as f64/t as f64).clamp(0.0,1.0))),
        _ => ("N/A".into(),None),
    }
}
fn gpu_panel(img: &mut RgbImage, g: &Gpu, x: u32, accent: Rgb<u8>) {
    let white = Rgb([235,242,250]);
    let muted = Rgb([140,157,179]);
    let name: String = g.name.chars().take(17).collect();
    at(img,&name,x,220,1,accent);
    at(img,&g.temperature.map_or("-- C".into(),|v|format!("{v:.0} C")),x,240,3,white);
    at(img,"VRAM",x,280,1,muted);
    let (mem,ratio) = memory(g);
    at(img,&mem,x,294,2,white);
    rect(img,x,317,144,6,Rgb([35,48,66]));
    if let Some(r)=ratio { rect(img,x,317,(144.0*r).round() as u32,6,accent); }
    at(img,&g.load.map_or("LOAD N/A".into(),|v|format!("LOAD {v}%")),x,336,1,muted);
}
pub fn dashboard(cpu: Option<&Path>, gpu: Option<&Path>) -> DynamicImage {
    let mut img = RgbImage::new(p::WIDTH,p::HEIGHT);
    for (x,y,px) in img.enumerate_pixels_mut() {
        let r = ((x as f64-239.5).powi(2)+(y as f64-239.5).powi(2)).sqrt();
        *px = if (222.0..225.0).contains(&r) { Rgb([34,68,88]) }
        else if r < 222.0 { Rgb([9,17,29]) } else { Rgb([0,0,0]) };
    }
    let cyan=Rgb([80,211,255]);
    let white=Rgb([235,242,250]);
    label(&mut img,"SYSTEM / LIVE",58,2,Rgb([140,157,179]));
    label(&mut img,"CPU PACKAGE",95,2,cyan);
    label(&mut img,&temp(cpu).map_or("-- C".into(),|v|format!("{v:.0} C")),122,6,white);
    rect(&mut img,83,194,314,2,Rgb([35,48,66]));
    let mut gpus=amd_gpus();
    if let Some(path)=gpu {
        if let Some(g)=gpus.first_mut() { g.temperature=temp(Some(path)); }
        else { gpus.push(Gpu { name:"GPU".into(),temperature:temp(Some(path)),..Gpu::default() }); }
    }
    let amd_count=gpus.len();
    gpus.extend(nvidia_gpus());
    if gpus.is_empty() { label(&mut img,"NO GPU METRICS",260,2,white); }
    else {
        // Rotate pairs every five seconds when more than two GPUs are present.
        let page_count=gpus.len().div_ceil(2);
        let page=(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()/5) as usize % page_count;
        for (slot,g) in gpus.iter().enumerate().skip(page*2).take(2) {
            gpu_panel(&mut img,g,if slot%2==0 {80} else {248},if slot<amd_count {Rgb([255,105,110])} else {Rgb([166,226,90])});
        }
        if page_count>1 { label(&mut img,&format!("GPU PAGE {}/{}",page+1,page_count),374,1,white); }
    }
    label(&mut img,"ION / TELEMETRY",398,1,Rgb([140,157,179]));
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
