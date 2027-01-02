//! Lighting of the Gigabyte RTX 3060 EAGLE OC V2 (RGB Fusion controller).
//! Protocol facts from OpenRGB's hardware support; see docs/rgb.md.
use crate::rgb::Color;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

const PCI: &str = "/sys/bus/pci/devices";
/// The exact card, by PCI identity.
const IDS: [(&str, &str); 4] = [
    ("vendor", "0x10de"),
    ("device", "0x2504"),
    ("subsystem_vendor", "0x1458"),
    ("subsystem_device", "0x4072"),
];
/// Other adapters on the card are display DDC/AUX buses and are never opened.
const ADAPTER: &str = "NVIDIA i2c adapter 1 ";
const ADDRESS: libc::c_ulong = 0x63;
const I2C_SLAVE: libc::c_ulong = 0x0703;
const PROBE: [u8; 4] = [0xab, 0, 0, 0];

/// Set the color in RAM. The persistent save command (0xAA) is never sent.
pub fn packet(color: Color) -> [u8; 4] {
    let [r, g, b] = color.0;
    [0x40, r, g, b]
}

fn is_controller(reply: [u8; 4]) -> bool {
    reply[0] == 0xab && matches!(reply[1], 0x10 | 0x11 | 0x12 | 0x14)
}

fn find_bus(root: &Path) -> Result<PathBuf> {
    let mut found = Vec::new();
    for card in fs::read_dir(root).context("read PCI devices")?.flatten() {
        let card = card.path();
        if !IDS
            .iter()
            .all(|(file, id)| fs::read_to_string(card.join(file)).is_ok_and(|v| v.trim() == *id))
        {
            continue;
        }
        for bus in fs::read_dir(&card)?.flatten() {
            let name = bus.file_name();
            if name.to_string_lossy().starts_with("i2c-")
                && fs::read_to_string(bus.path().join("name")).is_ok_and(|n| n.starts_with(ADAPTER))
            {
                found.push(Path::new("/dev").join(name));
            }
        }
    }
    ensure!(
        found.len() == 1,
        "expected one Gigabyte RTX 3060 EAGLE OC V2 lighting bus, found {}",
        found.len()
    );
    Ok(found.remove(0))
}

pub struct GpuRgb {
    file: File,
}

impl GpuRgb {
    pub fn open() -> Result<Self> {
        let bus = find_bus(Path::new(PCI))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&bus)
            .with_context(|| format!("open {}", bus.display()))?;
        // I2C_SLAVE (not _FORCE) fails if a kernel driver owns the address.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), I2C_SLAVE, ADDRESS) };
        ensure!(
            rc == 0,
            "select GPU lighting controller: {}",
            std::io::Error::last_os_error()
        );
        let mut gpu = Self { file };
        gpu.send(PROBE)?;
        let mut reply = [0; 4];
        for byte in &mut reply {
            gpu.file
                .read_exact(std::slice::from_mut(byte))
                .context("read GPU lighting controller")?;
        }
        ensure!(
            is_controller(reply),
            "unexpected GPU lighting controller reply {reply:02X?}"
        );
        Ok(gpu)
    }

    // The controller expects one I2C transaction per byte.
    fn send(&mut self, data: [u8; 4]) -> Result<()> {
        for byte in data {
            self.file
                .write_all(&[byte])
                .context("write GPU lighting controller")?;
        }
        Ok(())
    }

    pub fn write(&mut self, color: Color) -> Result<()> {
        self.send(packet(color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packet_and_probe() {
        assert_eq!(packet(Color([1, 2, 3])), [0x40, 1, 2, 3]);
        assert!(is_controller([0xab, 0x11, 0, 0]));
        assert!(!is_controller([0xab, 0xff, 0, 0]));
        assert!(!is_controller([0, 0x11, 0, 0]));
    }
    #[test]
    fn only_the_known_card_and_bus_match() {
        let root = std::env::temp_dir().join(format!("ionctl-pci-{}", std::process::id()));
        let card = root.join("0000:08:00.0");
        for (bus, name) in [
            ("i2c-21", "NVIDIA i2c adapter 1 at 8:00.0\n"),
            ("i2c-22", "NVIDIA i2c adapter 5 at 8:00.0\n"),
        ] {
            fs::create_dir_all(card.join(bus)).unwrap();
            fs::write(card.join(bus).join("name"), name).unwrap();
        }
        for (file, id) in IDS {
            fs::write(card.join(file), format!("{id}\n")).unwrap();
        }
        let found = find_bus(&root);
        fs::write(card.join("subsystem_device"), "0x0000\n").unwrap();
        let other = find_bus(&root);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.unwrap(), Path::new("/dev/i2c-21"));
        assert!(other.is_err());
    }
}
