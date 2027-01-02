use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use image::{AnimationDecoder, DynamicImage, ImageReader};
use ionctl::{
    alerts::{self, Alerts, Kind},
    dashboard::{self, Dashboard},
    gpu_rgb::GpuRgb,
    protocol as p, render, rgb,
    telemetry::{self, Snapshot},
    usb::{Device, Hid, RingRgb},
};
use std::{
    fs::File,
    io::BufReader,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(long, global = true)]
    device: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Enumerate matching devices without writing.
    List,
    /// Read LCD capabilities and current settings.
    Info,
    /// Export a rotated 480x480 preview; no device required.
    Render {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        rotate: f64,
    },
    /// Render a dashboard preview without connecting to the cooler.
    DashboardPreview {
        output: PathBuf,
        /// Use illustrative dual-GPU metrics rather than the current machine.
        #[arg(long)]
        sample: bool,
        /// Include an example alert (with --sample).
        #[arg(long, requires = "sample")]
        alert: bool,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        rotate: f64,
    },
    /// Export the binary RGB565 frame for offline inspection.
    Encode {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        rotate: f64,
    },
    #[command(subcommand)]
    Display(Display),
    /// Display a read-only recommended radiator fan curve.
    FanCurve {
        /// CPU temperature in Celsius (omit to show curve only).
        #[arg(long, allow_hyphen_values = true)]
        temperature: Option<f64>,
    },
    /// Control the Ion ring and fan LEDs (not fan speed).
    #[command(subcommand)]
    Rgb(Rgb),
}
#[derive(Subcommand)]
enum Rgb {
    /// Read lighting capabilities and current state.
    Info {
        #[arg(long, value_enum, default_value_t = Zone::All)]
        zone: Zone,
    },
    /// Set all lighting ports (or one port) to a static hex color.
    Set {
        color: rgb::Color,
        /// Select the ring, the fan ARGB ports, or both.
        #[arg(long, value_enum, default_value_t = Zone::All)]
        zone: Zone,
        /// One-based port number; omit for all ports.
        #[arg(long)]
        port: Option<u8>,
        /// Raw lighting brightness byte; preserve current value, or use 255 if fan state is unavailable.
        #[arg(long)]
        brightness: Option<u8>,
        /// Opt into statically verified, not yet hardware-validated lighting writes.
        #[arg(long)]
        experimental: bool,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Zone {
    All,
    Ring,
    Fans,
}
#[derive(Subcommand)]
enum Display {
    /// Set verified LCD brightness (0-100). No pump or fan commands.
    Brightness { percent: u8 },
    /// Set native quarter-turn orientation (0/90/180/270).
    Rotate {
        #[arg(allow_hyphen_values = true)]
        degrees: i32,
    },
    /// Set the LCD display mode to on or off.
    Power {
        #[arg(value_parser=["on","off"])]
        state: String,
    },
    /// Show a still image via the experimental bulk transport.
    Image {
        input: PathBuf,
        #[command(flatten)]
        options: Stream,
    },
    /// Play a GIF via the experimental bulk transport.
    Gif {
        input: PathBuf,
        #[command(flatten)]
        options: Stream,
    },
    /// Display live CPU and GPU temperatures from Linux hwmon.
    Dashboard {
        #[arg(long)]
        cpu_sensor: Option<PathBuf>,
        #[arg(long)]
        gpu_sensor: Option<PathBuf>,
        /// Change cooler lighting with CPU package temperature (blue to red).
        #[arg(long)]
        cpu_rgb: bool,
        /// Choose which cooler LEDs follow CPU temperature.
        #[arg(long, value_enum, default_value_t = Zone::All)]
        rgb_zone: Zone,
        /// Address an individual fan ARGB port instead of the broadcast.
        #[arg(long, requires = "cpu_rgb")]
        rgb_port: Option<u8>,
        /// Override lighting brightness (0-255). Does not control cooling.
        #[arg(long, requires = "cpu_rgb")]
        rgb_brightness: Option<u8>,
        /// Show the same color on a Gigabyte RTX 3060 EAGLE OC V2.
        #[arg(long, requires = "cpu_rgb")]
        gpu_rgb: bool,
        /// Seconds over which temperature changes are smoothed (0 = raw).
        #[arg(long, default_value_t = 8, value_parser=clap::value_parser!(u8).range(0..=60))]
        rgb_smoothing: u8,
        /// Show failed services, full disks and overheating on the screen, and
        /// pulse any lighting controlled by this command red.
        #[arg(long)]
        alerts: bool,
        /// Also watch the services of this logged-in user (needs root).
        #[arg(long, requires = "alerts")]
        alert_user: Option<String>,
        /// Service that may fail without an alert; a trailing * matches any
        /// ending. Can be repeated.
        #[arg(long, requires = "alerts")]
        alert_ignore: Vec<String>,
        #[command(flatten)]
        options: Stream,
    },
}
#[derive(Args)]
struct Stream {
    /// Enable statically verified but not hardware-tested streaming.
    #[arg(long)]
    experimental: bool,
    /// Software rotation in clockwise degrees, additional to native orientation.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    rotate: f64,
    /// Maximum frame rate (1-15).
    #[arg(long,default_value_t=5,value_parser=clap::value_parser!(u8).range(1..=15))]
    fps: u8,
    /// Run for N seconds (0 = until Ctrl-C).
    #[arg(long, default_value_t = 0)]
    seconds: u64,
}
fn load(path: &PathBuf) -> Result<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}
fn make_frame(image: &DynamicImage, angle: f64) -> Result<Vec<u8>> {
    render::encode(&render::render(image, angle)?)
}
struct Frame {
    pixels: Vec<u8>,
    duration: Duration,
}
fn gif_frames(path: &PathBuf, angle: f64) -> Result<Vec<Frame>> {
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.len() <= 32 * 1024 * 1024,
        "GIF exceeds 32 MiB"
    );
    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))?;
    use image::ImageDecoder;
    let (w, h) = decoder.dimensions();
    ensure!(w <= 2048 && h <= 2048, "GIF dimensions exceed 2048x2048");
    let mut frames = Vec::new();
    for frame in decoder.into_frames() {
        ensure!(
            frames.len() < 240,
            "GIF exceeds 240 frames; shorten it first"
        );
        let frame = frame?;
        let (num, den) = frame.delay().numer_denom_ms();
        let duration = Duration::from_secs_f64((num as f64 / den as f64 / 1000.0).max(0.02));
        frames.push(Frame {
            pixels: make_frame(&DynamicImage::ImageRgba8(frame.into_buffer()), angle)?,
            duration,
        });
    }
    ensure!(!frames.is_empty(), "GIF has no frames");
    Ok(frames)
}
struct TemperatureOptions {
    sensor: Option<PathBuf>,
    zone: Zone,
    port: Option<u8>,
    brightness: Option<u8>,
    gpu: bool,
    smoothing: Duration,
    snapshot: Arc<Mutex<Snapshot>>,
}

/// Remembers what one device shows, so it is only written when that changes.
struct Output {
    name: &'static str,
    last: Option<rgb::Color>,
    written: Instant,
    /// Rewrite an unchanged color this often, for devices other tools also set.
    refresh: Option<Duration>,
    failing: bool,
}
impl Output {
    fn new(name: &'static str, refresh: Option<Duration>) -> Self {
        Self {
            name,
            last: None,
            written: Instant::now(),
            refresh,
            failing: false,
        }
    }
    fn show(&mut self, color: rgb::Color, write: impl FnOnce(rgb::Color) -> Result<()>) {
        let due = if self.failing {
            self.written.elapsed() >= Duration::from_secs(5)
        } else {
            self.last != Some(color) || self.refresh.is_some_and(|r| self.written.elapsed() >= r)
        };
        if !due {
            return;
        }
        self.written = Instant::now();
        match write(color) {
            Ok(()) => {
                if self.failing {
                    eprintln!("RGB: {} recovered", self.name);
                }
                self.failing = false;
                self.last = Some(color);
            }
            Err(e) => {
                if !self.failing {
                    eprintln!("RGB: {} update failed, retrying every 5s: {e:#}", self.name);
                }
                self.failing = true;
            }
        }
    }
}

struct AlertOptions {
    user: Option<String>,
    ignore: Vec<String>,
}

/// Runs on its own thread, so a slow driver or systemd cannot stall animation.
fn run_telemetry(
    cpu: Option<PathBuf>,
    gpu: Option<PathBuf>,
    options: Option<AlertOptions>,
    shared: &Mutex<Snapshot>,
    running: &AtomicBool,
) {
    let mut gpus = telemetry::Gpus::default();
    let mut active = Alerts::default();
    let mut shown = Vec::new();
    for second in 0u64.. {
        if !running.load(Ordering::Relaxed) {
            return;
        }
        let mut next = Snapshot {
            cpu: render::temp(cpu.as_deref()),
            gpus: gpus.read(gpu.as_deref()),
            alerts: Vec::new(),
            taken: Instant::now(),
        };
        if let Some(options) = &options {
            let now = Instant::now();
            active.update(Kind::Cpu, alerts::hot_cpu(next.cpu), now);
            active.update(Kind::Gpu, alerts::hot_gpus(&next.gpus), now);
            if second % 60 == 0 {
                active.update(Kind::Disk, alerts::full_disks(), now);
            }
            if second % 30 == 0
                && let Some(failed) =
                    alerts::failed_services(options.user.as_deref(), &options.ignore)
            {
                active.update(Kind::Service, failed, now);
            }
            next.alerts = active.current(now);
            let names: Vec<_> = next
                .alerts
                .iter()
                .map(|a| format!("{}: {}", a.title, a.detail))
                .collect();
            if names != shown {
                eprintln!(
                    "Alerts: {}",
                    if names.is_empty() {
                        "none".into()
                    } else {
                        names.join(", ")
                    }
                );
                shown = names;
            }
        }
        *shared.lock().unwrap_or_else(|e| e.into_inner()) = next;
        thread::park_timeout(Duration::from_secs(1));
    }
}

fn available<T>(name: &str, device: Result<T>) -> Option<T> {
    device
        .map_err(|e| eprintln!("RGB: {name} unavailable: {e:#}"))
        .ok()
}

/// Runs beside the LCD stream: rendering telemetry must not stall the fades.
fn run_lighting(mut hid: Hid, options: TemperatureOptions, running: &AtomicBool) {
    const TICK: Duration = Duration::from_millis(66);
    const SENSOR: Duration = Duration::from_millis(500);
    let ring = (options.zone != Zone::Fans)
        .then(|| available("ring", hid.prepare_ring_rgb()))
        .flatten();
    let mut gpu = options
        .gpu
        .then(|| available("GPU", GpuRgb::open()))
        .flatten();
    let fans = (options.zone != Zone::Ring)
        .then(|| available("fan ARGB", hid.prepare_fan_rgb(options.port)))
        .flatten();
    let start = ring
        .as_ref()
        .and_then(RingRgb::initial_color)
        .unwrap_or(rgb::Color([0, 0, 0]));
    let mut fader = rgb::Fader::new(start, options.smoothing);
    let mut ring_out = Output::new("ring", None);
    let mut fans_out = Output::new("fan ARGB", None);
    // OpenRGB (boot service, manual use) can also set the GPU.
    let mut gpu_out = Output::new("GPU", Some(Duration::from_secs(10)));
    eprintln!(
        "RGB: CPU temperature gradient, blue <=40°C, cyan 55°C, green 62°C, amber 70°C, red >=85°C; {}s smoothing; ring {}, fans {}, GPU {}.",
        options.smoothing.as_secs(),
        ring.is_some(),
        fans.is_some(),
        gpu.is_some()
    );
    let mut temperature = render::temp(options.sensor.as_deref());
    let mut sampled = Instant::now();
    let mut previous = Instant::now();
    let started = Instant::now();
    let mut pulsing = false;
    let mut gpu_turn = false;
    while running.load(Ordering::Relaxed) {
        if sampled.elapsed() >= SENSOR {
            sampled = Instant::now();
            let next = render::temp(options.sensor.as_deref());
            if next.is_none() && temperature.is_some() {
                eprintln!("RGB: CPU sensor unavailable; lighting fades to black");
            }
            temperature = next;
            pulsing = options
                .snapshot
                .lock()
                .is_ok_and(|s| s.alerts.iter().any(|a| a.pulse));
        }
        let now = Instant::now();
        let mut target = fader.track(temperature, now - previous);
        if pulsing {
            let level = dashboard::pulse(started.elapsed().as_secs_f64());
            target = rgb::Color([(255.0 * level) as u8, 0, 0]);
        }
        let color = fader.fade(target, now - previous);
        previous = now;
        if let Some(ring) = &ring {
            ring_out.show(color, |c| hid.ring_rgb_write(ring, c, options.brightness));
        }
        if let Some(fans) = &fans {
            fans_out.show(color, |c| hid.fan_rgb_write(fans, c, options.brightness));
        }
        // The NVIDIA driver busy-waits about 5 ms per color, more CPU time than
        // everything else here together, so the GPU gets half the updates.
        gpu_turn = !gpu_turn;
        if let Some(gpu) = gpu.as_mut().filter(|_| gpu_turn) {
            gpu_out.show(color.scaled(options.brightness.unwrap_or(255)), |c| {
                gpu.write(c)
            });
        }
        thread::sleep(TICK.saturating_sub(now.elapsed()));
    }
}

fn stream(
    device: &Device,
    options: &Stream,
    cpu_lighting: Option<TemperatureOptions>,
    // Draws into the buffer; false means it is unchanged.
    mut draw: impl FnMut(Duration, &mut Vec<u8>) -> Result<bool>,
) -> Result<()> {
    ensure!(
        options.experimental,
        "bulk streaming is not yet hardware-tested; pass --experimental to opt in"
    );
    ensure!(options.rotate.is_finite(), "rotation must be finite");
    let mut hid = device.open()?;
    hid.caps()?.require_ion()?;
    let old_mode = hid.value(p::MODE)?;
    ensure!(old_mode <= 1, "unexpected display mode");
    let mut bulk = device.open_bulk()?;
    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    ctrlc::set_handler(move || flag.store(false, Ordering::Relaxed))?;
    let interval = Duration::from_secs_f64(1.0 / options.fps as f64);
    // Both threads use one locked HID session.
    let lighting = match cpu_lighting {
        Some(options) => {
            let hid = hid.share()?;
            let running = running.clone();
            Some(thread::spawn(move || run_lighting(hid, options, &running)))
        }
        None => None,
    };
    let start = Instant::now();
    // Never touch native rotation, LCD brightness, fan speed, pump, saving or
    // firmware. RGB is only changed when explicitly requested.
    eprintln!("Streaming to {} (Ctrl-C to stop).", device.node.display());
    let result = (|| -> Result<()> {
        if old_mode == 0 {
            hid.set_mode(true)?;
        }
        let mut last_alive = None::<Instant>;
        let mut pixels = Vec::new();
        let mut sent = None::<Instant>;
        while running.load(Ordering::Relaxed)
            && (options.seconds == 0 || start.elapsed() < Duration::from_secs(options.seconds))
        {
            let begin = Instant::now();
            if last_alive.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                hid.keepalive()?;
                last_alive = Some(Instant::now());
            }
            // The LCD needs a regular signal even when the picture is still.
            if draw(start.elapsed(), &mut pixels)?
                || sent.is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
            {
                p::send_frame(&mut bulk, &pixels)?;
                sent = Some(Instant::now());
            }
            let sleep = interval.saturating_sub(begin.elapsed());
            thread::sleep(sleep);
        }
        Ok(())
    })();
    running.store(false, Ordering::Relaxed);
    if lighting.is_some_and(|thread| thread.join().is_err()) {
        eprintln!("RGB: lighting thread panicked");
    }
    // Restore only the mode changed by this process, even on transfer error.
    let restore = if old_mode == 0 {
        hid.set_mode(false)
    } else {
        Ok(())
    };
    match (result, restore) {
        (Ok(()), r) => r,
        (Err(e), Ok(())) => Err(e),
        (Err(e), Err(r)) => Err(e.context(format!("also failed to restore display mode: {r}"))),
    }
}
fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::List => {
            let devices = ionctl::usb::discover()?;
            for d in &devices {
                println!(
                    "{} USB {:03}:{:03} 2516:0208",
                    d.node.display(),
                    d.bus,
                    d.address
                );
            }
            if devices.is_empty() {
                println!("No MasterLiquid 360 Ion found");
            }
        }
        Command::Info => {
            let d = Device::select(cli.device.as_deref())?;
            let h = d.open()?;
            let caps = h.caps()?;
            println!("{caps:#?}");
            println!("Display mode: {}", h.value(p::MODE)?);
            println!("Brightness: {}%", h.value(p::BRIGHTNESS)?);
            let code = h.value(p::ROTATION)?;
            println!(
                "Rotation: {} degrees (code {code})",
                p::rotation_degrees(code)?
            );
        }
        Command::Render {
            input,
            output,
            rotate,
        } => render::render(&load(&input)?, rotate)?.save(output)?,
        Command::DashboardPreview {
            output,
            sample,
            alert,
            rotate,
        } => {
            ensure!(rotate.is_finite(), "rotation must be finite");
            let snapshot = if sample {
                telemetry::sample(alert)
            } else {
                Snapshot {
                    cpu: render::temp(render::sensor("cpu").as_deref()),
                    gpus: telemetry::Gpus::default().read(None),
                    alerts: Vec::new(),
                    taken: Instant::now(),
                }
            };
            dashboard::decode(&Dashboard::new(rotate).draw_still(&snapshot)).save(output)?;
        }
        Command::Encode {
            input,
            output,
            rotate,
        } => std::fs::write(output, make_frame(&load(&input)?, rotate)?)?,
        Command::FanCurve { temperature } => {
            println!("Suggested radiator PWM curve (advisory only; no hardware commands):");
            for (t, pwm) in ionctl::cooling::FAN_CURVE {
                println!("{t:>3.0} °C  {pwm:>3.0}% PWM");
            }
            if let Some(t) = temperature {
                let pwm = ionctl::cooling::recommended_pwm(t).context("invalid CPU temperature")?;
                println!("{t:.1} °C -> {pwm:.0}% suggested PWM");
            }
            println!(
                "Verify actual RPM and sustained CPU temperatures; keep firmware/BIOS cooling enabled."
            );
        }
        Command::Rgb(Rgb::Info { zone }) => {
            let mut h = Device::select(cli.device.as_deref())?.open()?;
            let mut success = false;
            if zone != Zone::Fans {
                match (|| -> Result<()> {
                    println!("Ring supported effects: {:?}", h.ring_caps()?);
                    println!("{}", h.ring_status()?);
                    Ok(())
                })() {
                    Ok(()) => success = true,
                    Err(e) => eprintln!("Ring: {e:#}"),
                }
            }
            if zone != Zone::Ring {
                match h.rgb_caps() {
                    Ok(caps) => {
                        println!("Fan ARGB {caps:#?}");
                        success = true;
                        match h.rgb_global_status(&caps) {
                            Ok(Some(state)) => println!("{state}"),
                            Ok(None) => {
                                eprintln!("Fan ARGB status unavailable (capabilities confirmed)")
                            }
                            Err(e) => eprintln!("Fan ARGB status: {e:#}"),
                        }
                    }
                    Err(e) => eprintln!("Fan ARGB: {e:#}"),
                }
            }
            ensure!(
                success,
                "no requested lighting controller returned a status"
            );
        }
        Command::Rgb(Rgb::Set {
            color,
            port,
            brightness,
            experimental,
            zone,
        }) => {
            ensure!(
                experimental,
                "RGB writes require --experimental until hardware validated"
            );
            ensure!(
                port.is_none() || zone == Zone::Fans,
                "--port requires --zone fans"
            );
            let mut h = Device::select(cli.device.as_deref())?.open()?;
            let mut errors = Vec::new();
            if zone != Zone::Fans {
                match h.ring_set(color, brightness) {
                    Ok(state) => println!("RGB readback: {state}"),
                    Err(e) => errors.push(format!("Ring: {e:#}")),
                }
            }
            if zone != Zone::Ring {
                match h.rgb_set(port, color, brightness) {
                    Ok(Some(state)) => println!("RGB readback: {state}"),
                    Ok(None) => eprintln!(
                        "Fan ARGB color sent, but no status readback. Verify the physical LEDs."
                    ),
                    Err(e) => errors.push(format!("Fan ARGB: {e:#}")),
                }
            }
            ensure!(errors.is_empty(), "{}", errors.join("\n"));
            println!(
                "Static {color} requested; verify physical LEDs. See individual readback results above."
            );
        }
        Command::Display(display) => match display {
            Display::Brightness { percent } => {
                p::brightness(percent)?;
                Device::select(cli.device.as_deref())?
                    .open()?
                    .set_brightness(percent)?;
                println!("LCD brightness readback: {percent}%");
            }
            Display::Rotate { degrees } => {
                p::rotation(degrees)?;
                Device::select(cli.device.as_deref())?
                    .open()?
                    .set_rotation(degrees)?;
                println!("LCD rotation readback: {} degrees", degrees.rem_euclid(360));
            }
            Display::Power { state } => {
                Device::select(cli.device.as_deref())?
                    .open()?
                    .set_mode(state == "on")?;
                println!("LCD mode readback: {state}");
            }
            Display::Image { input, options } => {
                let pixels = make_frame(&load(&input)?, options.rotate)?;
                stream(
                    &Device::select(cli.device.as_deref())?,
                    &options,
                    None,
                    |_, out| {
                        out.clone_from(&pixels);
                        Ok(true)
                    },
                )?;
            }
            Display::Gif { input, options } => {
                let frames = gif_frames(&input, options.rotate)?;
                let total: Duration = frames.iter().map(|f| f.duration).sum();
                stream(
                    &Device::select(cli.device.as_deref())?,
                    &options,
                    None,
                    |elapsed, out| {
                        let mut t =
                            Duration::from_secs_f64(elapsed.as_secs_f64() % total.as_secs_f64());
                        for f in &frames {
                            if t < f.duration {
                                out.clone_from(&f.pixels);
                                return Ok(true);
                            }
                            t = t.saturating_sub(f.duration);
                        }
                        out.clone_from(&frames.last().unwrap().pixels);
                        Ok(true)
                    },
                )?;
            }
            Display::Dashboard {
                cpu_sensor,
                gpu_sensor,
                cpu_rgb,
                rgb_zone,
                rgb_port,
                rgb_brightness,
                gpu_rgb,
                rgb_smoothing,
                alerts,
                alert_user,
                alert_ignore,
                options,
            } => {
                ensure!(
                    rgb_port.is_none() || rgb_zone != Zone::Ring,
                    "--rgb-port selects the fan ARGB port, not the ring"
                );
                let cpu = cpu_sensor.or_else(|| render::sensor("cpu"));
                let gpu = gpu_sensor.or_else(|| render::sensor("gpu"));
                eprintln!("CPU sensor: {cpu:?}; GPU sensor: {gpu:?} (N/A if not found)");
                ensure!(options.rotate.is_finite(), "rotation must be finite");
                let snapshot = Arc::new(Mutex::new(Snapshot {
                    cpu: render::temp(cpu.as_deref()),
                    gpus: Vec::new(),
                    alerts: Vec::new(),
                    taken: Instant::now(),
                }));
                let running = Arc::new(AtomicBool::new(true));
                let sampler = {
                    let (cpu, snapshot, running) = (cpu.clone(), snapshot.clone(), running.clone());
                    let alerts = alerts.then_some(AlertOptions {
                        user: alert_user,
                        ignore: alert_ignore,
                    });
                    thread::spawn(move || run_telemetry(cpu, gpu, alerts, &snapshot, &running))
                };
                let mut dashboard = Dashboard::new(options.rotate);
                let mut previous = Duration::ZERO;
                let result = stream(
                    &Device::select(cli.device.as_deref())?,
                    &options,
                    cpu_rgb.then(|| TemperatureOptions {
                        sensor: cpu.clone(),
                        zone: rgb_zone,
                        port: rgb_port,
                        brightness: rgb_brightness,
                        gpu: gpu_rgb,
                        smoothing: Duration::from_secs(rgb_smoothing.into()),
                        snapshot: snapshot.clone(),
                    }),
                    |elapsed, out| {
                        let dt = elapsed - previous;
                        previous = elapsed;
                        let now = snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        Ok(dashboard.draw(&now, dt, out))
                    },
                );
                running.store(false, Ordering::Relaxed);
                sampler.thread().unpark();
                let _ = sampler.join();
                result?;
            }
        },
    }
    Ok(())
}
fn main() -> Result<()> {
    run(Cli::parse()).context("ionctl")
}
