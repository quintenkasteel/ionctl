use crate::protocol::{self as p, BulkSink, Caps};
use anyhow::{Context, Result, bail, ensure};
use rusb::{DeviceHandle, Direction, GlobalContext, TransferType};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    time::Duration,
};

const SYS: &str = "/sys/class/hidraw";
#[derive(Debug)]
pub struct Device {
    pub node: PathBuf,
    pub bus: u8,
    pub address: u8,
}
pub fn discover() -> Result<Vec<Device>> {
    let mut result = Vec::new();
    let entries = match fs::read_dir(SYS) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(e).context("cannot read Linux hidraw sysfs"),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path().join("device");
        let uevent = match fs::read_to_string(path.join("uevent")) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !uevent
            .lines()
            .any(|l| l.eq_ignore_ascii_case("HID_ID=0003:00002516:00000208"))
        {
            continue;
        }
        let real = path.canonicalize()?;
        let mut usb_parent = None;
        for parent in real.ancestors() {
            if fs::read_to_string(parent.join("idVendor")).is_ok_and(|s| s.trim() == "2516")
                && fs::read_to_string(parent.join("idProduct")).is_ok_and(|s| s.trim() == "0208")
            {
                usb_parent = Some(parent);
                break;
            }
        }
        let parent = usb_parent.context("could not locate matching USB parent")?;
        let bus = fs::read_to_string(parent.join("busnum"))?.trim().parse()?;
        let address = fs::read_to_string(parent.join("devnum"))?.trim().parse()?;
        result.push(Device {
            node: Path::new("/dev").join(entry.file_name()),
            bus,
            address,
        });
    }
    result.sort_by(|a, b| a.node.cmp(&b.node));
    Ok(result)
}
impl Device {
    pub fn select(node: Option<&Path>) -> Result<Self> {
        let mut found = discover()?;
        if let Some(node) = node {
            found.retain(|d| d.node == node);
        }
        ensure!(
            found.len() == 1,
            "expected exactly one Ion device, found {}; specify --device /dev/hidrawN",
            found.len()
        );
        Ok(found.remove(0))
    }
    pub fn open(&self) -> Result<Hid> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.node)
            .with_context(|| format!("open {}; check udev permissions", self.node.display()))?;
        // Advisory lock prevents two ionctl sessions from fighting over display state.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        ensure!(
            rc == 0,
            "could not lock device (another session may be active)"
        );
        let h = Hid { file };
        // Query the opened fd itself; sysfs discovery alone is not enough on hot-plug.
        let mut info = [0u8; 8];
        h.ioctl(0x03, 2, &mut info)?;
        ensure!(
            u32::from_ne_bytes(info[0..4].try_into()?) == 3
                && u16::from_ne_bytes(info[4..6].try_into()?) == p::VID
                && u16::from_ne_bytes(info[6..8].try_into()?) == p::PID,
            "opened device is not the expected Ion USB HID"
        );
        // HIDIOCGRDESCSIZE returns the actual descriptor length. HIDIOCGRDESC
        // rejects requests larger than that length, even though its ABI buffer
        // always contains HID_MAX_DESCRIPTOR_SIZE (4096) bytes.
        let mut size = [0u8; 4];
        h.ioctl(0x01, 2, &mut size)?;
        let descriptor_size = u32::from_ne_bytes(size);
        ensure!(
            (1..=4096).contains(&descriptor_size),
            "invalid HID descriptor size: {descriptor_size}"
        );
        let mut desc = vec![0; 4100];
        desc[..4].copy_from_slice(&descriptor_size.to_ne_bytes());
        h.ioctl(0x02, 2, &mut desc)?;
        let len = u32::from_ne_bytes(desc[..4].try_into()?) as usize;
        let expected = p::hex(include_str!("../fixtures/report-descriptor.hex"))?;
        ensure!(
            len == expected.len() && desc.get(4..4 + len) == Some(expected.as_slice()),
            "HID descriptor differs from the researched model; refusing all IO"
        );
        Ok(h)
    }
    pub fn open_bulk(&self) -> Result<Bulk> {
        let devices = rusb::devices()?;
        let dev = devices
            .iter()
            .find(|d| d.bus_number() == self.bus && d.address() == self.address)
            .context("USB device disappeared")?;
        let desc = dev.device_descriptor()?;
        ensure!(
            desc.vendor_id() == p::VID && desc.product_id() == p::PID,
            "USB device changed"
        );
        let cfg = dev.active_config_descriptor()?;
        let valid = cfg
            .interfaces()
            .filter(|i| i.number() == 1)
            .flat_map(|i| i.descriptors())
            .any(|i| {
                i.setting_number() == 0
                    && i.class_code() == 255
                    && i.sub_class_code() == 1
                    && i.protocol_code() == 0
                    && i.num_endpoints() == 1
                    && i.endpoint_descriptors().any(|e| {
                        e.address() == 1
                            && e.direction() == Direction::Out
                            && e.transfer_type() == TransferType::Bulk
                            && e.max_packet_size() == 512
                    })
            });
        ensure!(valid, "unexpected bulk interface");
        let h = dev
            .open()
            .context("open USB device; check udev permissions")?;
        // Never detach a kernel driver, set configuration, or claim interface 2 (DFU).
        h.claim_interface(1)
            .context("claim LCD-only bulk interface 1")?;
        Ok(Bulk { handle: h })
    }
}
pub struct Hid {
    file: File,
}
impl Hid {
    // Linux generic ioctl encoding (x86_64/aarch64 and other asm-generic targets).
    fn ioctl(&self, nr: u32, dir: u32, buf: &mut [u8]) -> Result<usize> {
        let request = ((dir << 30) | ((buf.len() as u32) << 16) | (u32::from(b'H') << 8) | nr)
            as libc::c_ulong;
        let n = unsafe { libc::ioctl(self.file.as_raw_fd(), request, buf.as_mut_ptr()) };
        if n < 0 {
            return Err(std::io::Error::last_os_error())
                .context(format!("hidraw ioctl 0x{nr:02x}"));
        }
        Ok(n as usize)
    }
    pub fn get(&self, id: u8) -> Result<Vec<u8>> {
        let len = match id {
            p::CAPABILITIES => 22,
            p::MODE | p::BRIGHTNESS | p::ROTATION => 2,
            _ => bail!("report not in LCD read allowlist"),
        };
        let mut data = vec![0; len];
        data[0] = id;
        let n = self.ioctl(0x07, 3, &mut data)?;
        ensure!(
            n == len && data[0] == id,
            "unexpected feature report response"
        );
        Ok(data)
    }
    pub fn caps(&self) -> Result<Caps> {
        Caps::parse(&self.get(p::CAPABILITIES)?)
    }
    pub fn value(&self, id: u8) -> Result<u8> {
        p::value(&self.get(id)?, id)
    }
    fn set(&self, mut data: [u8; 2]) -> Result<()> {
        self.caps()?.require_ion()?;
        let n = self.ioctl(0x06, 3, &mut data)?;
        ensure!(n == 2, "short HID feature write");
        ensure!(
            self.value(data[0])? == data[1],
            "setting readback did not match"
        );
        Ok(())
    }
    pub fn set_brightness(&self, n: u8) -> Result<()> {
        self.set(p::brightness(n)?)
    }
    pub fn set_rotation(&self, n: i32) -> Result<()> {
        self.set(p::rotation(n)?)
    }
    pub fn set_mode(&self, enabled: bool) -> Result<()> {
        self.set([p::MODE, u8::from(enabled)])
    }
    pub fn keepalive(&mut self) -> Result<()> {
        // Only used after verified LCD capability check in streaming session.
        let n = self
            .file
            .write(&p::KEEP_ALIVE)
            .context("LCD keepalive output report")?;
        ensure!(n == 2, "short keepalive output");
        Ok(())
    }
}
pub struct Bulk {
    handle: DeviceHandle<GlobalContext>,
}
impl BulkSink for Bulk {
    fn send(&mut self, data: &[u8]) -> Result<()> {
        let n = self.handle.write_bulk(1, data, Duration::from_secs(2))?;
        ensure!(
            n == data.len(),
            "short LCD bulk transfer: {n}/{}",
            data.len()
        );
        Ok(())
    }
}
impl Drop for Bulk {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(1);
    }
}
