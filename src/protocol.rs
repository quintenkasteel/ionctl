use anyhow::{Result, bail, ensure};

pub const VID: u16 = 0x2516;
pub const PID: u16 = 0x0208;
pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 480;
pub const FRAME_LEN: usize = WIDTH as usize * HEIGHT as usize * 2;
pub const HEADER: [u8; 12] = [12, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub const CAPABILITIES: u8 = 0x14;
pub const MODE: u8 = 0x15;
pub const KEEP_ALIVE: [u8; 2] = [0x02, 3];
pub const BRIGHTNESS: u8 = 0x17;
pub const ROTATION: u8 = 0x18;

pub fn hex(s: &str) -> Result<Vec<u8>> {
    let s: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    ensure!(s.is_ascii() && s.len() % 2 == 0, "invalid hex string");
    (0..s.len())
        .step_by(2)
        .map(|i| Ok(u8::from_str_radix(&s[i..i + 2], 16)?))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Caps {
    pub modes: Vec<u8>,
    pub interface: u8,
    pub width: u16,
    pub height: u16,
    pub format: u8,
    pub max_fps: u8,
}
impl Caps {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        ensure!(
            raw.len() == 22 && raw[0] == CAPABILITIES,
            "unexpected capability report"
        );
        let mut fields: [Option<&[u8]>; 7] = [None; 7];
        let mut rest = &raw[1..];
        while !rest.is_empty() {
            ensure!(rest.len() >= 2, "truncated TLV");
            let (tag, len) = (rest[0] as usize, rest[1] as usize);
            ensure!(
                tag > 0 && tag < fields.len() && fields[tag].is_none(),
                "unknown or duplicate TLV tag"
            );
            ensure!(rest.len() >= 2 + len, "truncated TLV value");
            fields[tag] = Some(&rest[2..2 + len]);
            rest = &rest[2 + len..];
        }
        let get = |tag: usize, n: usize| -> Result<&[u8]> {
            match fields[tag] {
                Some(v) if v.len() == n => Ok(v),
                _ => bail!("invalid TLV {tag}"),
            }
        };
        Ok(Self {
            modes: get(1, 2)?.to_vec(),
            interface: get(2, 1)?[0],
            width: u16::from_le_bytes(get(3, 2)?.try_into()?),
            height: u16::from_le_bytes(get(4, 2)?.try_into()?),
            format: get(5, 1)?[0],
            max_fps: get(6, 1)?[0],
        })
    }
    pub fn require_ion(&self) -> Result<()> {
        ensure!(
            self.modes == [0, 1]
                && self.interface == 1
                && self.width == 480
                && self.height == 480
                && self.format == 1
                && self.max_fps == 30,
            "unexpected LCD capabilities; refusing writes: {self:?}"
        );
        Ok(())
    }
}
pub fn value(raw: &[u8], id: u8) -> Result<u8> {
    ensure!(
        raw.len() == 2 && raw[0] == id,
        "unexpected report 0x{id:02x}"
    );
    Ok(raw[1])
}
pub fn brightness(percent: u8) -> Result<[u8; 2]> {
    ensure!(percent <= 100, "brightness must be 0..100");
    Ok([BRIGHTNESS, percent])
}
pub fn rotation(degrees: i32) -> Result<[u8; 2]> {
    let angle = degrees.rem_euclid(360);
    ensure!(
        angle % 90 == 0,
        "hardware only supports quarter turns; use image --rotate for arbitrary angles"
    );
    Ok([ROTATION, (angle / 90 + 1) as u8])
}
pub fn rotation_degrees(code: u8) -> Result<u16> {
    ensure!((1..=4).contains(&code), "unknown rotation code {code}");
    Ok(u16::from(code - 1) * 90)
}
pub fn rgb565(r: u8, g: u8, b: u8) -> [u8; 2] {
    let (r, g, b) = (
        u16::from(r) * 31 / 255,
        u16::from(g) * 63 / 255,
        u16::from(b) * 31 / 255,
    );
    ((r << 11) | (g << 5) | b).to_le_bytes()
}
pub trait BulkSink {
    fn send(&mut self, data: &[u8]) -> Result<()>;
}
pub fn send_frame(sink: &mut impl BulkSink, payload: &[u8]) -> Result<()> {
    ensure!(payload.len() == FRAME_LEN, "invalid RGB565 frame length");
    sink.send(&HEADER)?;
    sink.send(payload)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture() {
        let c = Caps::parse(
            &hex(include_str!("../fixtures/lcd-features.txt")
                .lines()
                .next()
                .unwrap())
            .unwrap(),
        )
        .unwrap();
        c.require_ion().unwrap();
        assert_eq!(c.width, 480);
        assert_eq!(c.max_fps, 30);
        assert_eq!(
            hex(include_str!("../fixtures/report-descriptor.hex"))
                .unwrap()
                .len(),
            344
        );
    }
    #[test]
    fn reject_bad_reports() {
        assert!(Caps::parse(&[0x14, 1, 2]).is_err());
        let mut b = hex(include_str!("../fixtures/lcd-features.txt")
            .lines()
            .next()
            .unwrap())
        .unwrap();
        b[2] = 255;
        assert!(Caps::parse(&b).is_err());
        assert!(value(&[0x18, 2, 0], ROTATION).is_err());
    }
    #[test]
    fn controls() {
        assert_eq!(rotation(90).unwrap(), [0x18, 2]);
        assert_eq!(rotation(-90).unwrap(), [0x18, 4]);
        assert!(rotation(12).is_err());
        assert_eq!(rotation_degrees(2).unwrap(), 90);
        assert_eq!(brightness(80).unwrap(), [0x17, 80]);
        assert!(brightness(101).is_err());
    }
    #[test]
    fn colors() {
        assert_eq!(rgb565(255, 0, 0), [0, 248]);
        assert_eq!(rgb565(0, 255, 0), [224, 7]);
        assert_eq!(rgb565(0, 0, 255), [31, 0]);
        assert_eq!(rgb565(255, 255, 255), [255, 255]);
    }
    #[test]
    fn transfer_order() {
        #[derive(Default)]
        struct Mock(Vec<Vec<u8>>);
        impl BulkSink for Mock {
            fn send(&mut self, d: &[u8]) -> Result<()> {
                self.0.push(d.to_vec());
                Ok(())
            }
        }
        let mut m = Mock::default();
        assert!(send_frame(&mut m, &[0]).is_err());
        assert!(m.0.is_empty());
        send_frame(&mut m, &vec![0; FRAME_LEN]).unwrap();
        assert_eq!(m.0[0], HEADER);
        assert_eq!(m.0[1].len(), 460800);
    }
}
