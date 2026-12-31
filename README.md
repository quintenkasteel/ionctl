# ionctl

Native Rust Linux LCD control for the Cooler Master MasterLiquid 360 Ion
(USB `2516:0208`). No Wine, proprietary runtime, custom kernel module, firmware
flashing or cooling control.

**Status:** protocol implementation based on user-supplied device descriptors/readbacks
and static analysis of official MasterCTRL 1.5.2.246. No physical cooler is available
in development/CI; device writes are not yet hardware-validated. Streaming requires
explicit `--experimental`. See [protocol evidence](docs/PROTOCOL.md).

## Build on Linux (Fish-compatible)

Install Rust using [rustup](https://rustup.rs/) and have a C compiler and
pkg-config installed (Ubuntu: `sudo apt install build-essential pkg-config`).
Then:

```fish
git clone https://github.com/quintenkasteel/ionctl
cd ionctl
cargo build --release --locked
cargo test --locked
sudo install -m 755 target/release/ionctl /usr/local/bin/ionctl
sudo install -m 644 udev/70-ionctl.rules /etc/udev/rules.d/70-ionctl.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw
sudo udevadm trigger --subsystem-match=usb --attr-match=idVendor=2516 --attr-match=idProduct=0208
```

The udev rules authorize the active local seat, not every user. Reboot or replug
the USB connection during a normal shutdown if permissions do not update.
Headless sessions may require an administrator-managed restricted device group.
Only use root for initial diagnostics if required.

## First use

```fish
ionctl list
ionctl info
ionctl display brightness 80
ionctl display rotate 90
```

Hardware rotation is 0, 90, 180 or 270 degrees. The prior 30-degree hypothesis
was incorrect: 30 is maximum FPS. The observed hardware setting was code 2
(90 degrees). Device reads are checked after every setting write. No persistent
save command is sent; persistence across reboot is not guaranteed.

### Arbitrary rotation and content

```fish
ionctl render photo.png preview.png --rotate=-12
ionctl encode preview.png frame.rgb565
ionctl display image photo.png --rotate=-12 --experimental --seconds 10
ionctl display gif animation.gif --rotate=-12 --experimental --fps 15
ionctl display dashboard --rotate=-12 --experimental --seconds 10
```

Software rotation is clockwise, additive to hardware orientation. Use the preview
to calibrate direction; the correct sign depends on how the cooler is mounted.
For a first hardware test, try an asymmetric image showing an arrow and RGB blocks.
The stream sends images at up to 15 FPS (conservative host limit; device advertises
30). It does not write onboard flash. A static image is resent until Ctrl-C or
the optional duration elapses. No promise that the last image will persist.
If a streaming session turns an initially disabled LCD on, it attempts to restore
the previous mode on normal exit/error/Ctrl-C. Abrupt process termination or
unplugging can prevent restoration.

The dashboard reads CPU package (Intel coretemp / AMD k10temp) and AMD GPU
edge temperatures. Missing/ambiguous readings show N/A. Override sensor paths:

```fish
ionctl display dashboard --experimental --cpu-sensor /sys/class/hwmon/hwmon2/temp1_input --gpu-sensor /sys/class/hwmon/hwmon4/temp1_input
```

If multiple matching coolers exist, specify `--device /dev/hidrawN`.

## Safety and scope

- Only VID/PID 2516:0208 and the exact 344-byte descriptor are allowed.
- Reads only from LCD feature reports 0x14, 0x15, 0x17, 0x18.
- Writes limited to known LCD mode/brightness/rotation reports and the vendor's
  explicit keepalive when streaming. No generic command, reset, save, fan,
  pump or firmware operations.
- USB bulk interface 1 must match the observed endpoint descriptor. Interface 2
  (DFU) is never claimed. No kernel-driver detach or USB reset.
- Never run concurrently with another cooler controller. Check CPU temperatures
  using your usual system monitoring while first validating this driver.

MIT. This independent project is not affiliated with Cooler Master.
