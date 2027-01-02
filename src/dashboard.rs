//! The animated dashboard. Cost is kept low by redrawing text only when a
//! reading changes and painting the moving gauges straight into the rotated
//! RGB565 frame; an unchanged frame is not drawn or sent at all.
use crate::{
    alerts::Alert,
    protocol as p,
    render::{rect, text},
    rgb::{Color, temperature_color},
    telemetry::{Gpu, Snapshot},
};
use image::{Rgb, RgbImage};
use std::time::Duration;

const SIZE: usize = p::WIDTH as usize;
const MIDDLE: f32 = (SIZE as f32 - 1.0) / 2.0;
const WHITE: Rgb<u8> = Rgb([241, 245, 249]);
const MUTED: Rgb<u8> = Rgb([151, 168, 188]);
const TRACK: [u8; 3] = [35, 48, 66];
const AMD: Rgb<u8> = Rgb([89, 205, 255]);
const NVIDIA: Rgb<u8> = Rgb([147, 171, 255]);
const RED: [u8; 3] = [255, 40, 40];
/// CPU gauge range in °C.
const CPU_RANGE: (f64, f64) = (20.0, 100.0);
/// Seconds for a full alert pulse.
pub const PULSE_SECONDS: f64 = 4.0;
const PULSE_STEPS: u8 = 14;
/// Readings older than this are shown as missing.
const STALE: Duration = Duration::from_secs(10);

/// Brightness of an alert pulse, 0..=1.
pub fn pulse(seconds: f64) -> f64 {
    0.5 - 0.5 * (std::f64::consts::TAU * seconds / PULSE_SECONDS).cos()
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t) as u8)
}

struct GaugePixel {
    index: u32,
    /// Distance along the arc in pixels.
    along: f32,
    coverage: f32,
    color: [u8; 3],
}

/// An arc whose pixels are known in advance, in rotated screen positions.
struct Gauge {
    pixels: Vec<GaugePixel>,
    length: f32,
    shown: f64,
    target: f64,
}

impl Gauge {
    /// Angles are clockwise from the top; `color` maps the position 0..=1.
    fn new(
        rotation: f32,
        center: (f32, f32),
        radius: (f32, f32),
        (start, sweep): (f32, f32),
        color: impl Fn(f32) -> [u8; 3],
    ) -> Self {
        let (sin, cos) = rotation.to_radians().sin_cos();
        let length = sweep.to_radians() * (radius.0 + radius.1) / 2.0;
        let mut pixels = Vec::new();
        for index in 0..SIZE * SIZE {
            let (x, y) = (
                (index % SIZE) as f32 - MIDDLE,
                (index / SIZE) as f32 - MIDDLE,
            );
            let (x, y) = (
                cos * x + sin * y + MIDDLE - center.0,
                -sin * x + cos * y + MIDDLE - center.1,
            );
            let r = x.hypot(y);
            let coverage = (r - radius.0 + 0.5).min(radius.1 - r + 0.5).clamp(0.0, 1.0);
            let t = (x.atan2(-y).to_degrees() - start).rem_euclid(360.0) / sweep;
            if coverage > 0.0 && t <= 1.0 {
                pixels.push(GaugePixel {
                    index: index as u32,
                    along: t * length,
                    coverage,
                    color: color(t),
                });
            }
        }
        Self {
            pixels,
            length,
            shown: 0.0,
            target: 0.0,
        }
    }

    /// Glide to the target; true while still moving.
    fn advance(&mut self, dt: Duration) -> bool {
        if self.shown == self.target {
            return false;
        }
        self.shown = self.target + (self.shown - self.target) * (-dt.as_secs_f64() / 0.35).exp();
        // Less than half a pixel left to move is not visible.
        if (self.shown - self.target).abs() * f64::from(self.length) < 0.5 {
            self.shown = self.target;
        }
        true
    }

    fn paint(&self, base: &[[u8; 3]], frame: &mut [u8], track: [u8; 3]) {
        let end = self.shown as f32 * self.length;
        for px in &self.pixels {
            let i = px.index as usize;
            let filled = if self.shown > 0.0 {
                (end - px.along + 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let [r, g, b] = mix(base[i], mix(track, px.color, filled), px.coverage);
            frame[i * 2..i * 2 + 2].copy_from_slice(&p::rgb565(r, g, b));
        }
    }
}

/// Precomputed bilinear rotation of the round visible area.
struct Rotation(Vec<(u32, u32, u16, u16)>);

impl Rotation {
    fn new(degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self(
            (0..SIZE * SIZE)
                .filter_map(|out| {
                    let (x, y) = ((out % SIZE) as f32 - MIDDLE, (out / SIZE) as f32 - MIDDLE);
                    if x.hypot(y) > 230.0 {
                        return None;
                    }
                    let (x, y) = (cos * x + sin * y + MIDDLE, -sin * x + cos * y + MIDDLE);
                    let from = y.floor() as usize * SIZE + x.floor() as usize;
                    Some((
                        out as u32,
                        from as u32,
                        (x.fract() * 256.0) as u16,
                        (y.fract() * 256.0) as u16,
                    ))
                })
                .collect(),
        )
    }

    fn apply(&self, image: &RgbImage, out: &mut [[u8; 3]]) {
        let source = image.as_raw().as_chunks::<3>().0;
        for &(to, from, fx, fy) in &self.0 {
            let from = from as usize;
            let (fx, fy) = (u32::from(fx), u32::from(fy));
            let (a, b) = (source[from], source[from + 1]);
            let (c, d) = (source[from + SIZE], source[from + SIZE + 1]);
            out[to as usize] = std::array::from_fn(|i| {
                let top = u32::from(a[i]) * (256 - fx) + u32::from(b[i]) * fx;
                let bottom = u32::from(c[i]) * (256 - fx) + u32::from(d[i]) * fx;
                ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8
            });
        }
    }
}

#[derive(PartialEq, Clone, Default)]
struct Panel {
    name: String,
    amd: bool,
    temperature: String,
    load: String,
    memory: String,
    /// VRAM bar length in pixels.
    bar: Option<u32>,
}

/// Everything that is not animated. Redrawn only when it differs.
#[derive(PartialEq, Clone, Default)]
struct Scene {
    cpu: String,
    panels: Vec<Panel>,
    page: Option<(usize, usize)>,
    alert: Option<(String, String)>,
}

fn panel(g: &Gpu) -> Panel {
    const GIB: f64 = 1073741824.0;
    let memory = match (g.used, g.total) {
        (Some(used), Some(total)) if total > 0 => Some((used as f64, total as f64)),
        _ => None,
    };
    Panel {
        name: g
            .name
            .replace("GRAPHICS", "")
            .trim()
            .chars()
            .take(16)
            .collect(),
        amd: g.amd,
        temperature: g.temperature.map_or("—".into(), |t| format!("{t:.0}°")),
        load: g.load.map_or("—".into(), |l| format!("{l}%")),
        memory: memory.map_or("N/A".into(), |(used, total)| {
            format!("{:.1} / {:.0} GiB", used / GIB, total / GIB)
        }),
        bar: memory.map(|(used, total)| (132.0 * (used / total).clamp(0.0, 1.0)).round() as u32),
    }
}

pub struct Dashboard {
    rotation: Rotation,
    background: RgbImage,
    scene: Option<Scene>,
    /// The rotated scene, as colors for blending and as a ready-made frame.
    base: Vec<[u8; 3]>,
    base_frame: Vec<u8>,
    cpu: Gauge,
    /// Load gauges: left, right, and centered when there is only one GPU.
    loads: [Gauge; 3],
    alert: Gauge,
    clock: Duration,
    /// Brightness step of the alert pulse now on screen.
    pulse_step: u8,
}

impl Dashboard {
    pub fn new(rotation: f64) -> Self {
        let rotation = rotation.rem_euclid(360.0) as f32;
        let mut background = RgbImage::new(p::WIDTH, p::HEIGHT);
        for (x, y, px) in background.enumerate_pixels_mut() {
            let r = (x as f32 - MIDDLE).hypot(y as f32 - MIDDLE);
            if r < 228.0 {
                let t = 1.0 - r / 228.0;
                *px = Rgb([8.0 + 9.0 * t, 13.0 + 15.0 * t, 22.0 + 24.0 * t].map(|v| v as u8));
            }
        }
        let (low, high) = CPU_RANGE;
        let load = |x, color: [u8; 3]| {
            Gauge::new(
                rotation,
                (x, 264.0),
                (42.0, 49.0),
                (225.0, 270.0),
                move |_| color,
            )
        };
        Self {
            rotation: Rotation::new(rotation),
            background,
            scene: None,
            base: vec![[0; 3]; SIZE * SIZE],
            base_frame: vec![0; p::FRAME_LEN],
            cpu: Gauge::new(
                rotation,
                (MIDDLE, MIDDLE),
                (211.0, 225.0),
                (225.0, 270.0),
                |t| {
                    temperature_color(low + f64::from(t) * (high - low))
                        .unwrap_or(Color([0; 3]))
                        .0
                },
            ),
            loads: [
                load(150.0, AMD.0),
                load(330.0, NVIDIA.0),
                load(240.0, AMD.0),
            ],
            alert: Gauge::new(
                rotation,
                (MIDDLE, MIDDLE),
                (211.0, 225.0),
                (139.0, 82.0),
                |_| RED,
            ),
            clock: Duration::ZERO,
            pulse_step: 0,
        }
    }

    /// Advance the animation and draw into `frame`. False if nothing changed.
    pub fn draw(&mut self, snapshot: &Snapshot, dt: Duration, frame: &mut Vec<u8>) -> bool {
        self.clock += dt;
        let stale = snapshot.taken.elapsed() >= STALE;
        let cpu = snapshot.cpu.filter(|_| !stale);
        let gpus: &[Gpu] = if stale { &[] } else { &snapshot.gpus };
        let turn =
            |count: usize, seconds: u64| (self.clock.as_secs() / seconds) as usize % count.max(1);
        let pages = gpus.len().div_ceil(2);
        let page = turn(pages, 5);
        let visible: Vec<&Gpu> = gpus.iter().skip(page * 2).take(2).collect();
        let alert_number = turn(snapshot.alerts.len(), 5);
        let alert: Option<&Alert> = snapshot.alerts.get(alert_number);
        let scene = Scene {
            cpu: cpu.map_or("—".into(), |t| format!("{t:.0}°C")),
            panels: visible.iter().map(|g| panel(g)).collect(),
            page: (pages > 1).then_some((page + 1, pages)),
            alert: alert.map(|a| {
                let title = match snapshot.alerts.len() {
                    1 => a.title.into(),
                    n => format!("{} {}/{n}", a.title, alert_number + 1),
                };
                (title, a.detail.clone())
            }),
        };

        let (low, high) = CPU_RANGE;
        self.cpu.target = cpu.map_or(0.0, |t| ((t - low) / (high - low)).clamp(0.0, 1.0));
        for gauge in &mut self.loads {
            gauge.target = 0.0;
        }
        for (slot, gpu) in visible.iter().enumerate() {
            let gauge = if visible.len() == 1 { 2 } else { slot };
            self.loads[gauge].target = gpu.load.map_or(0.0, |l| (l as f64 / 100.0).clamp(0.0, 1.0));
        }
        let pulsing = snapshot.alerts.iter().any(|a| a.pulse);
        // A slow pulse looks smooth in these steps and needs half the frames.
        let step = if pulsing {
            (pulse(self.clock.as_secs_f64()) * f64::from(PULSE_STEPS)).round() as u8
        } else {
            0
        };
        let mut changed = step != self.pulse_step;
        self.pulse_step = step;
        changed |= self.cpu.advance(dt);
        for gauge in &mut self.loads {
            changed |= gauge.advance(dt);
        }
        if self.scene.as_ref() != Some(&scene) {
            self.draw_scene(&scene);
            self.scene = Some(scene);
            changed = true;
        }
        if !changed && frame.len() == p::FRAME_LEN {
            return false;
        }

        frame.clear();
        frame.extend_from_slice(&self.base_frame);
        // A calm alert stays lit dimly; a pulsing one also tints the CPU track.
        let level = f32::from(step) / f32::from(PULSE_STEPS);
        let track = mix(TRACK, RED, level * 0.35);
        self.cpu.paint(&self.base, frame, track);
        match visible.len() {
            0 => {}
            1 => self.loads[2].paint(&self.base, frame, TRACK),
            _ => {
                self.loads[0].paint(&self.base, frame, TRACK);
                self.loads[1].paint(&self.base, frame, TRACK);
            }
        }
        if alert.is_some() {
            let color = mix([110, 20, 24], RED, level);
            self.alert.paint(&self.base, frame, color);
        }
        true
    }

    /// Skip the gliding, for still previews.
    pub fn draw_still(&mut self, snapshot: &Snapshot) -> Vec<u8> {
        let mut frame = Vec::new();
        for _ in 0..2 {
            self.draw(snapshot, Duration::from_secs(1000), &mut frame);
        }
        self.draw(
            snapshot,
            Duration::from_secs_f64(PULSE_SECONDS / 2.0),
            &mut frame,
        );
        frame
    }

    fn draw_scene(&mut self, scene: &Scene) {
        let mut img = self.background.clone();
        let divider = Rgb(TRACK);
        text(&mut img, "CPU", 240, 88, 18.0, 200.0, MUTED);
        text(&mut img, &scene.cpu, 240, 158, 72.0, 260.0, WHITE);
        rect(&mut img, 95, 182, 290, 1, divider);
        if scene.panels.is_empty() {
            text(&mut img, "No GPU metrics", 240, 275, 22.0, 300.0, WHITE);
        }
        let pair = scene.panels.len() > 1;
        for (slot, g) in scene.panels.iter().enumerate() {
            let x = match (pair, slot) {
                (false, _) => 240,
                (true, 0) => 150,
                _ => 330,
            };
            let accent = if g.amd { AMD } else { NVIDIA };
            text(&mut img, &g.name, x, 207, 15.0, 150.0, accent);
            text(&mut img, &g.temperature, x + 3, 275, 31.0, 76.0, WHITE);
            text(&mut img, &g.load, x, 307, 14.0, 44.0, MUTED);
            text(&mut img, &g.memory, x, 338, 15.0, 140.0, WHITE);
            rect(&mut img, x - 66, 347, 132, 6, divider);
            if let Some(length) = g.bar {
                rect(&mut img, x - 66, 347, length, 6, accent);
            }
        }
        if pair {
            rect(&mut img, 239, 198, 1, 155, divider);
        }
        if let Some((title, detail)) = &scene.alert {
            text(&mut img, title, 240, 386, 17.0, 240.0, Rgb([255, 96, 96]));
            text(&mut img, detail, 240, 410, 17.0, 205.0, WHITE);
        } else {
            let label = scene
                .page
                .map_or("ION  /  LIVE".into(), |(n, of)| format!("GPU {n}/{of}"));
            text(&mut img, &label, 240, 395, 14.0, 200.0, MUTED);
        }
        self.rotation.apply(&img, &mut self.base);
        for (px, out) in self.base.iter().zip(self.base_frame.as_chunks_mut::<2>().0) {
            *out = p::rgb565(px[0], px[1], px[2]);
        }
    }
}

/// Expand a frame to an ordinary image.
pub fn decode(frame: &[u8]) -> RgbImage {
    RgbImage::from_fn(p::WIDTH, p::HEIGHT, |x, y| {
        let i = (y as usize * SIZE + x as usize) * 2;
        let v = u32::from(u16::from_le_bytes([frame[i], frame[i + 1]]));
        Rgb([
            ((v >> 11) * 255 / 31) as u8,
            ((v >> 5 & 63) * 255 / 63) as u8,
            ((v & 31) * 255 / 31) as u8,
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{render, telemetry::sample};
    use std::time::Instant;
    const TICK: Duration = Duration::from_millis(66);

    #[test]
    fn rotation_matches_the_general_renderer() {
        let upright = decode(&Dashboard::new(0.0).draw_still(&sample(true)));
        let expected = render::render(&upright.into(), 60.0).unwrap();
        let rotated = decode(&Dashboard::new(60.0).draw_still(&sample(true)));
        let difference: u64 = expected
            .as_raw()
            .iter()
            .zip(rotated.as_raw())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let mean = difference as f64 / expected.as_raw().len() as f64;
        assert!(mean < 2.5, "mean difference {mean}");
    }

    #[test]
    fn draws_only_while_something_moves() {
        let (mut dashboard, mut frame) = (Dashboard::new(60.0), Vec::new());
        let mut snapshot = sample(false);
        snapshot.taken = Instant::now();
        assert!(dashboard.draw(&snapshot, TICK, &mut frame));
        assert_eq!(frame.len(), p::FRAME_LEN);
        for _ in 0..60 {
            dashboard.draw(&snapshot, TICK, &mut frame);
        }
        assert!(!dashboard.draw(&snapshot, TICK, &mut frame));
        snapshot.cpu = Some(80.0);
        let before = frame.clone();
        assert!(dashboard.draw(&snapshot, TICK, &mut frame));
        assert_ne!(before, frame);
        snapshot.alerts = sample(true).alerts;
        let drawn = (0..600)
            .filter(|_| dashboard.draw(&snapshot, TICK, &mut frame))
            .count();
        assert!((200..350).contains(&drawn), "{drawn} of 600 frames");
        // A calm alert costs nothing once drawn.
        snapshot.alerts[0].pulse = false;
        dashboard.draw(&snapshot, TICK, &mut frame);
        assert!(!dashboard.draw(&snapshot, TICK, &mut frame));
    }

    #[test]
    fn missing_readings_and_any_number_of_gpus() {
        let mut snapshot = sample(false);
        snapshot.cpu = None;
        for count in 0..5 {
            snapshot.gpus = vec![Gpu::default(); count];
            let frame = Dashboard::new(12.0).draw_still(&snapshot);
            assert_eq!(frame.len(), p::FRAME_LEN);
        }
    }
}
