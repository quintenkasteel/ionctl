//! Lighting-only protocol, derived from MasterCTRL's ARGBCtrlSubDevice.
//! See docs/rgb.md for evidence and hardware-validation status.
use anyhow::{Result, ensure};
use std::{fmt, str::FromStr};

pub const CAPABILITIES: u8 = 0x0d;
pub const CAPABILITIES_LEN: usize = 17;
pub const CONTROL: u8 = 0x10;
pub const CONTROL_LEN: usize = 31;
pub const REQUEST: u8 = 0x11;
pub const STATIC: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl FromStr for Color {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let value = value.strip_prefix('#').unwrap_or(value);
        ensure!(
            value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()),
            "expected six hexadecimal RGB digits (RRGGBB)"
        );
        Ok(Self([
            u8::from_str_radix(&value[0..2], 16)?,
            u8::from_str_radix(&value[2..4], 16)?,
            u8::from_str_radix(&value[4..6], 16)?,
        ]))
    }
}
impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0[0], self.0[1], self.0[2])
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Caps {
    pub ports: u8,
    pub effects: Vec<u8>,
}
impl Caps {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() == CAPABILITIES_LEN && raw[0] == CAPABILITIES,
            "unexpected RGB capabilities report"
        );
        let (ports, count) = (raw[3], usize::from(raw[5]));
        // MasterCTRL allocates a fixed 16-entry port table.
        ensure!(
            (1..=16).contains(&ports),
            "unexpected RGB port count {ports}"
        );
        ensure!(
            (1..=raw.len() - 6).contains(&count),
            "invalid RGB effect count {count}"
        );
        Ok(Self {
            ports,
            effects: raw[6..6 + count].to_vec(),
        })
    }

    pub fn require_static(&self) -> Result<()> {
        ensure!(
            self.effects.contains(&STATIC),
            "device does not advertise static RGB"
        );
        Ok(())
    }

    pub fn port(&self, port: u8) -> Result<()> {
        ensure!(
            (1..=self.ports).contains(&port),
            "RGB port must be 1..={}",
            self.ports
        );
        Ok(())
    }
}

/// Query current lighting control, not cooling state. Device 0 addresses the
/// complete port when there are no individually enumerated subdevices.
pub fn query(caps: &Caps, port: u8) -> Result<[u8; 4]> {
    caps.port(port)?;
    Ok([REQUEST, port, 0, 7])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lighting {
    pub port: u8,
    pub device: u8,
    pub effect: u8,
    pub color_mode: u8,
    pub direction: u8,
    pub speed: u8,
    pub brightness: u8,
    pub led_size: u8,
    pub colors: Vec<Color>,
}
impl Lighting {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() == CONTROL_LEN && raw[0] == CONTROL,
            "unexpected RGB lighting report"
        );
        let count = usize::from(raw[9]);
        ensure!(count <= 7, "invalid RGB color count {count}");
        Ok(Self {
            port: raw[1],
            device: raw[2],
            effect: raw[3],
            color_mode: raw[4],
            direction: raw[5],
            speed: raw[6],
            brightness: raw[7],
            led_size: raw[8],
            colors: raw[10..10 + count * 3]
                .as_chunks::<3>()
                .0
                .iter()
                .copied()
                .map(Color)
                .collect(),
        })
    }

    pub fn matches(&self, color: Color) -> bool {
        self.effect == STATIC && self.color_mode == 1 && self.colors == [color]
    }

    /// Construct only the known static effect. Preserve the existing speed and
    /// LED size; brightness defaults to its current value, never a guessed maximum.
    /// No persistence, firmware or cooling commands are encoded here.
    pub fn static_packet(
        &self,
        caps: &Caps,
        port: Option<u8>,
        color: Color,
        brightness: Option<u8>,
    ) -> Result<[u8; CONTROL_LEN]> {
        caps.require_static()?;
        let target = match port {
            Some(p) => {
                caps.port(p)?;
                p
            }
            // MasterCTRL's all-port mapping: port 0 on multi-port controllers,
            // 0xff on single-port controllers; device byte is always 0.
            None if caps.ports > 1 => 0,
            None => 0xff,
        };
        let mut raw = [0; CONTROL_LEN];
        raw[..10].copy_from_slice(&[
            CONTROL,
            target,
            0,
            STATIC,
            1,
            1,
            self.speed,
            brightness.unwrap_or(self.brightness),
            if self.led_size == 0 { 8 } else { self.led_size },
            1,
        ]);
        raw[10..13].copy_from_slice(&color.0);
        Ok(raw)
    }
}

impl fmt::Display for Lighting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "port {} device {}: effect 0x{:02X}, brightness {}, colors",
            self.port, self.device, self.effect, self.brightness
        )?;
        for color in &self.colors {
            write!(f, " {color}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps(ports: u8) -> Caps {
        let mut raw = [0; CAPABILITIES_LEN];
        raw[0] = CAPABILITIES;
        raw[3] = ports;
        raw[5] = 2;
        raw[6..8].copy_from_slice(&[3, 5]);
        Caps::parse(&raw).unwrap()
    }
    fn lighting() -> Lighting {
        let mut raw = [0; CONTROL_LEN];
        raw[..13].copy_from_slice(&[0x10, 1, 0, 5, 2, 1, 4, 80, 0, 1, 255, 0, 0]);
        Lighting::parse(&raw).unwrap()
    }
    #[test]
    fn exact_static_packet() {
        let p = lighting()
            .static_packet(&caps(4), None, "0000ff".parse().unwrap(), None)
            .unwrap();
        assert_eq!(&p[..13], &[0x10, 0, 0, 3, 1, 1, 4, 80, 8, 1, 0, 0, 255]);
        assert_eq!(&p[13..], &[0; 18]);
        assert_eq!(
            lighting()
                .static_packet(&caps(1), None, Color([1, 2, 3]), None)
                .unwrap()[1],
            0xff
        );
        assert_eq!(
            lighting()
                .static_packet(&caps(4), Some(2), Color([1, 2, 3]), Some(50))
                .unwrap()[1],
            2
        );
    }
    #[test]
    fn validation() {
        assert!("zzzzzz".parse::<Color>().is_err());
        assert!("€123".parse::<Color>().is_err());
        assert_eq!("#00aaFF".parse::<Color>().unwrap(), Color([0, 170, 255]));
        assert!(Caps::parse(&[0; 17]).is_err());
        assert!(Lighting::parse(&[0; 31]).is_err());
        assert_eq!(query(&caps(4), 4).unwrap(), [0x11, 4, 0, 7]);
        assert!(query(&caps(4), 0).is_err());
        assert!(query(&caps(4), 5).is_err());
        assert!(
            lighting()
                .static_packet(
                    &Caps {
                        ports: 4,
                        effects: vec![5]
                    },
                    None,
                    Color([0, 0, 255]),
                    None
                )
                .is_err()
        );
    }
}

/// General lighting controller (pump housing ring), distinct from fan ARGB.
pub const RING_CAPABILITIES: u8 = 0x08;
pub const RING_CAPABILITIES_LEN: usize = 14;
pub const RING_CONTROL: u8 = 0x09;
pub const RING_CONTROL_LEN: usize = 29;

pub fn ring_effects(raw: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        raw.len() == RING_CAPABILITIES_LEN && raw[0] == RING_CAPABILITIES,
        "unexpected ring capabilities report"
    );
    let count = usize::from(raw[2]);
    ensure!(
        (1..=raw.len() - 3).contains(&count),
        "invalid ring effect count {count}"
    );
    Ok(raw[3..3 + count].to_vec())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ring {
    pub effect: u8,
    pub color_mode: u8,
    pub direction: u8,
    pub speed: u8,
    pub brightness: u8,
    pub led_size: u8,
    pub colors: Vec<Color>,
}
impl Ring {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() == RING_CONTROL_LEN && raw[0] == RING_CONTROL,
            "unexpected ring lighting report"
        );
        let count = usize::from(raw[7]);
        ensure!(count <= 7, "invalid ring color count {count}");
        Ok(Self {
            effect: raw[1],
            color_mode: raw[2],
            direction: raw[3],
            speed: raw[4],
            brightness: raw[5],
            led_size: raw[6],
            colors: raw[8..8 + count * 3]
                .as_chunks::<3>()
                .0
                .iter()
                .copied()
                .map(Color)
                .collect(),
        })
    }

    pub fn static_packet(
        &self,
        effects: &[u8],
        color: Color,
        brightness: Option<u8>,
    ) -> Result<[u8; RING_CONTROL_LEN]> {
        ensure!(
            effects.contains(&STATIC),
            "ring does not advertise static RGB"
        );
        let mut raw = [0; RING_CONTROL_LEN];
        raw[..8].copy_from_slice(&[
            RING_CONTROL,
            STATIC,
            1,
            1,
            self.speed,
            brightness.unwrap_or(self.brightness),
            self.led_size,
            1,
        ]);
        raw[8..11].copy_from_slice(&color.0);
        Ok(raw)
    }
    pub fn matches(&self, color: Color) -> bool {
        self.effect == STATIC && self.color_mode == 1 && self.colors == [color]
    }
}
impl fmt::Display for Ring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Ring: effect 0x{:02X}, brightness {}, colors",
            self.effect, self.brightness
        )?;
        for color in &self.colors {
            write!(f, " {color}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod ring_tests {
    use super::*;
    #[test]
    fn exact_ring_packet() {
        let mut caps = [0; 14];
        caps[..5].copy_from_slice(&[0x08, 0, 2, 3, 5]);
        let effects = ring_effects(&caps).unwrap();
        let mut status = [0; 29];
        status[..11].copy_from_slice(&[0x09, 5, 2, 1, 4, 80, 8, 1, 255, 0, 0]);
        let r = Ring::parse(&status).unwrap();
        let packet = r.static_packet(&effects, Color([0, 0, 255]), None).unwrap();
        assert_eq!(&packet[..11], &[0x09, 3, 1, 1, 4, 80, 8, 1, 0, 0, 255]);
        assert_eq!(&packet[11..], &[0; 18]);
        assert!(Ring::parse(&packet).unwrap().matches(Color([0, 0, 255])));
        assert!(r.static_packet(&[5], Color([0, 0, 255]), None).is_err());
        caps[2] = 12;
        assert!(ring_effects(&caps).is_err());
        status[7] = 8;
        assert!(Ring::parse(&status).is_err());
    }
}
