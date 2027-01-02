//! Conditions worth interrupting the normal lighting and screen for.
use crate::telemetry::Gpu;
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs,
    process::Command,
    time::{Duration, Instant},
};

/// Ordered by urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Cpu,
    Gpu,
    Disk,
    Service,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU TOO HOT",
            Kind::Gpu => "GPU TOO HOT",
            Kind::Disk => "DISK ALMOST FULL",
            Kind::Service => "SERVICE FAILED",
        }
    }
    /// How long the condition must hold before it is reported.
    fn raise(self) -> Duration {
        Duration::from_secs(match self {
            Kind::Cpu | Kind::Gpu => 20,
            Kind::Disk | Kind::Service => 0,
        })
    }
    /// How long it must be gone. A failing service on a timer leaves the
    /// failed state for a moment on every retry.
    fn clear(self) -> Duration {
        Duration::from_secs(match self {
            Kind::Cpu | Kind::Gpu => 30,
            Kind::Disk | Kind::Service => 180,
        })
    }
}

/// Overheating keeps pulsing; the rest calms down to a banner after this.
const PULSE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub title: &'static str,
    pub detail: String,
    /// Pulse the lights, rather than only showing the banner.
    pub pulse: bool,
}

struct State {
    first: Instant,
    last: Instant,
    raised: Option<Instant>,
}

#[derive(Default)]
pub struct Alerts {
    active: BTreeMap<(Kind, String), State>,
}

impl Alerts {
    /// Report everything of this kind that is wrong right now.
    pub fn update(&mut self, kind: Kind, wrong: Vec<String>, now: Instant) {
        for detail in wrong {
            let state = self.active.entry((kind, detail)).or_insert(State {
                first: now,
                last: now,
                raised: None,
            });
            state.last = now;
            if state.raised.is_none() && now - state.first >= kind.raise() {
                state.raised = Some(now);
            }
        }
        self.active.retain(|(k, _), state| {
            *k != kind || state.last == now || {
                state.raised.is_some() && now - state.last < kind.clear()
            }
        });
    }

    pub fn current(&self, now: Instant) -> Vec<Alert> {
        self.active
            .iter()
            .filter_map(|((kind, detail), state)| {
                let raised = state.raised?;
                Some(Alert {
                    title: kind.title(),
                    detail: detail.clone(),
                    pulse: *kind < Kind::Disk || now - raised < PULSE,
                })
            })
            .collect()
    }
}

/// The CPU throttles itself at 100°C and touches the 90s in short bursts.
pub fn hot_cpu(temperature: Option<f64>) -> Vec<String> {
    temperature
        .filter(|t| *t >= 97.0)
        .map(|_| "CPU package".into())
        .into_iter()
        .collect()
}

pub fn hot_gpus(gpus: &[Gpu]) -> Vec<String> {
    gpus.iter()
        .filter(|g| g.hot)
        .map(|g| g.name.clone())
        .collect()
}

fn disk_mounts(mounts: &str) -> Vec<&str> {
    let mut seen = Vec::new();
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let (device, path, fs) = (fields.next()?, fields.next()?, fields.next()?);
            // Only local disks: a dead network mount would block the check.
            if !device.starts_with("/dev/")
                || device.starts_with("/dev/loop")
                || !matches!(fs, "ext4" | "xfs" | "btrfs" | "vfat" | "f2fs")
                || seen.contains(&device)
            {
                return None;
            }
            seen.push(device);
            Some(path)
        })
        .collect()
}

fn used_percent(path: &str) -> Option<u64> {
    let path = CString::new(path).ok()?;
    // SAFETY: valid C string and a live, correctly typed output value.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        stat
    };
    let used = stat.f_blocks.checked_sub(stat.f_bfree)?;
    let usable = used + stat.f_bavail;
    (usable > 0).then(|| used * 100 / usable)
}

pub fn full_disks() -> Vec<String> {
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    disk_mounts(&mounts)
        .into_iter()
        .filter(|path| used_percent(path).is_some_and(|used| used >= 95))
        .map(str::to_owned)
        .collect()
}

/// Desktop housekeeping that fails routinely on headless machines.
const NOISE: [&str; 4] = [
    "apport-autoreport.service",
    "snap.*",
    "xdg-desktop-portal*",
    "run-*",
];

fn matches(pattern: &str, unit: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => unit.starts_with(prefix),
        None => unit == pattern || unit.strip_suffix(".service") == Some(pattern),
    }
}

fn failed_units(listing: &str, ignore: &[String]) -> Vec<String> {
    listing
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|unit| {
            !NOISE
                .into_iter()
                .chain(ignore.iter().map(String::as_str))
                .any(|pattern| matches(pattern, unit))
        })
        .map(|unit| unit.trim_end_matches(".service").to_owned())
        .collect()
}

/// None when systemd could not be asked, which is not the same as no failures.
pub fn failed_services(user: Option<&str>, ignore: &[String]) -> Option<Vec<String>> {
    let list = |user: Option<&str>| {
        let mut command = Command::new("/usr/bin/timeout");
        command.args(["3s", "/usr/bin/systemctl"]);
        if let Some(user) = user {
            // Through the system bus: /run/user is hidden from the service.
            command.args(["--user", "-M", &format!("{user}@")]);
        }
        let output = command
            .args([
                "list-units",
                "--failed",
                "--plain",
                "--no-legend",
                "--type=service",
            ])
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| failed_units(&String::from_utf8_lossy(&output.stdout), ignore))
    };
    let mut failed = list(None)?;
    if user.is_some() {
        // Not logged in yet: still report the system's services.
        failed.extend(list(user).unwrap_or_default());
    }
    Some(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: Duration = Duration::from_secs(1);

    #[test]
    fn heat_must_persist_and_keeps_pulsing() {
        let (mut alerts, t) = (Alerts::default(), Instant::now());
        let hot = || hot_cpu(Some(98.0));
        for i in 0..20 {
            alerts.update(Kind::Cpu, hot(), t + S * i);
            assert!(alerts.current(t + S * i).is_empty());
        }
        // One cool second restarts the count.
        alerts.update(Kind::Cpu, hot_cpu(Some(80.0)), t + S * 20);
        alerts.update(Kind::Cpu, hot(), t + S * 21);
        assert!(alerts.current(t + S * 21).is_empty());
        for i in 21..1000 {
            alerts.update(Kind::Cpu, hot(), t + S * i);
        }
        assert!(alerts.current(t + S * 999)[0].pulse);
        alerts.update(Kind::Cpu, vec![], t + S * 1020);
        assert_eq!(alerts.current(t + S * 1020).len(), 1);
        alerts.update(Kind::Cpu, vec![], t + S * 1030);
        assert!(alerts.current(t + S * 1030).is_empty());
    }

    #[test]
    fn retrying_service_is_one_alert_that_calms_down() {
        let (mut alerts, t) = (Alerts::default(), Instant::now());
        for i in 0..60 {
            let now = t + S * 30 * i;
            // Every tenth check catches the service mid-retry.
            let failed = if i % 10 == 9 {
                vec![]
            } else {
                vec!["x".into()]
            };
            alerts.update(Kind::Service, failed, now);
            let current = alerts.current(now);
            assert_eq!(current.len(), 1);
            assert_eq!(current[0].pulse, i < 20);
        }
    }

    #[test]
    fn urgent_alerts_come_first() {
        let (mut alerts, t) = (Alerts::default(), Instant::now());
        alerts.update(Kind::Service, vec!["a".into()], t);
        alerts.update(Kind::Disk, vec!["/".into()], t);
        assert_eq!(alerts.current(t)[0].detail, "/");
    }

    #[test]
    fn unit_filtering() {
        let listing = "apport-autoreport.service loaded failed failed X\n\
            snap.a.b.service loaded failed failed X\n\
            web.service loaded failed failed X\nmine.service loaded failed failed X\n";
        assert_eq!(failed_units(listing, &["mine".into()]), ["web"]);
        assert!(failed_units("", &[]).is_empty());
    }

    #[test]
    fn local_disks_once() {
        let mounts = "/dev/mapper/root / ext4 rw 0 0\n/dev/mapper/root /snap/x ext4 ro 0 0\n\
            /dev/loop1 /snap/y squashfs ro 0 0\nnas:/x /mnt/nas nfs rw 0 0\n\
            /dev/sda1 /mnt/backup ext4 rw 0 0\n";
        assert_eq!(disk_mounts(mounts), ["/", "/mnt/backup"]);
        assert!(used_percent("/").is_some_and(|p| p <= 100));
    }
}
