# RGB integration

Target devices: MSI Mystic Light 1462:7d32 (MAG Z690 TORPEDO), Gigabyte RTX
3060 EAGLE OC V2 and Cooler Master MasterLiquid 360 Ion 2516:0208.
The requested startup color is static blue `0000FF`.

## Cooler Master ring and fan LEDs

The exact MasterCTRL 1.5.2.246 CMAgent.exe identified in
[PROTOCOL.md](PROTOCOL.md) was inspected statically. It implements **two
lighting controllers** on HID usage page FFFD, independent of cooling and LCD
reports. The product-specific capability construction for PID 0208 marks the
general lighting housing as a **ring** (0x14034b310–0x14034b430). The ARGB
controller handles downstream lighting ports. The owner confirmed the ring report readback (static effect 03, brightness 255,
color 0000FF). The fan controller advertised one port but port 1 returned no
lighting response on Linux. Fan LEDs still need physical validation.

| Report | Usage / collection | Length incl. ID | Transfer / meaning |
|---|---|---:|---|
| 08 | FFFD:20 / 1 | 14 | GET_FEATURE ring capabilities |
| 09 | FFFD:21 / 1 | 29 | GET/SET_FEATURE ring lighting |
| 0D | FFFD:30 / 2 | 17 | GET_FEATURE fan ARGB capabilities |
| 10 | FFFD:33 / 2 | 31 | Output static set / interrupt input lighting state |
| 11 | FFFD:34 / 2 | 4 | Output query (subcommand 07) |

The general lighting capabilities reader allocates a 23-byte buffer, but our
exact descriptor advertises 14 bytes; Linux requests the descriptor length.
Both capability formats list supported effects. Writes are refused unless
static (03) is advertised. The ring effect count is byte 2, starting at
byte 3; ARGB port count is byte 3 and effect count byte 5, starting at byte 6.
All offsets are zero-based, including the report ID.

### Static packet layouts

- Ring: `09 03 01 01 speed brightness led_size 01 R G B`, then 18 zero bytes.
- ARGB: `10 port device 03 01 01 speed brightness led_size 01 R G B`,
  then 18 zero bytes. For the vendor's all-port operation, port is 00 on
  multi-port controllers and FF on single-port controllers; device is 00.
  Explicit physical ports are 1-based. The vendor queries each port using
  the four-byte packet `11 port 00 07` and receives report 10. For an
  all-device action MasterCTRL passes FF/FF to its high-level setter, which
  first calls the getter with the same arguments; the driver also tries the
  wire broadcast address as a read-only diagnostic.
- Speed, brightness and LED size are taken from the current lighting state
  (ARGB substitutes LED size 8 for zero, matching the vendor). If no ARGB
  lighting status arrives, static writes use defaults speed 1, brightness 255,
  LED size 8, after exact VID/PID, descriptor and static capability validation.
  Optional brightness is a raw 0–255 lighting intensity, not cooling speed. The
  direction and color mode are 01 (left-to-right, custom respectively).
- The ring uses control SET_REPORT(Feature), wValue 0309; ARGB uses control
  SET_REPORT(Output), wValue 0210/0211. Both use bmRequestType 21, bRequest 09,
  wIndex 0. Linux uses HIDIOCSFEATURE and HIDIOCSOUTPUT respectively, without
  detaching any kernel driver. The ARGB readback waits up to two seconds per
  port, ignoring unrelated reports.

### Reproducible evidence

Addresses are VAs in the identified CMAgent.exe (base 0x140000000).

| VA | Finding |
|---|---|
| 0x1402348d9–0x140234dba | FFFD usages 30,33,34 → slots 03,06,07; usages 20,21 → slots 1A,1B |
| 0x14034e393–0x14034e853 | General lighting capability lookup and effect list |
| 0x14034ea70–0x14034f3cb | General lighting feature read, 29-byte packet |
| 0x14034f3d0–0x14034fd01 | General lighting feature write, static-packet fields |
| 0x14004b730–0x14004c337 | ARGB capabilities and supported effect enumeration |
| 0x140048608–0x140048893 | One-based ARGB port iteration and device-zero fallback |
| 0x14004eb00–0x14004f953 | ARGB lighting state read and field extraction |
| 0x14004f970–0x140050339 | ARGB lighting setter and all-port mapping |
| 0x140054750–0x140054790 | Lighting query subtype 07 |
| 0x140065364–0x14006538b | All-device setter uses FF/FF |
| 0x140054a0d–0x140054a86 | Setter initializes a state buffer and calls getter; does not abort if getter returns false |
| 0x1400506dd–0x14005076c | Four-byte query packet construction |
| 0x140397470–0x140397524 | Static effect string mapping to 03 |
| 0x14018c460–0x14018c59c | Hex color components in source order |
| 0x14035b9d0 / 0x14035bb10 | Control output / feature transfers |

No vendor binaries or disassembly are distributed. No reset, persistent
configuration, firmware update, pump or fan-speed command is implemented.

## First physical test

Stop the dashboard before opening HID (exclusive lock). Always restart it
after testing; use semicolons on Fish so it restarts even if RGB fails.

```fish
sudo systemctl stop ionctl-dashboard; sudo /usr/local/bin/ionctl rgb info; sudo /usr/local/bin/ionctl rgb set 0000FF --experimental; sudo systemctl start ionctl-dashboard
```

Check whether both the housing ring and fans are blue; readback alone does not
prove the LEDs visibly changed. If necessary test either zone individually:
`ionctl rgb set 0000FF --zone ring --experimental` or
`ionctl rgb set 0000FF --zone fans --experimental`. Use `--port N` with
`--zone fans` to test an individual advertised ARGB port.
The driver refuses writes if capabilities are missing or static mode is not
listed. The ring still requires a valid state read. Fan timeout (but not an
I/O or malformed report error) permits the vendor-shaped static packet to be
sent under the already-required experimental flag. Without a subsequent
readback the CLI reports the transfer as sent, not confirmed. Report the full
output if the lighting is unchanged.

## CPU-temperature lighting

Run the dashboard and lighting on the same exclusively locked HID connection:

```fish
sudo systemctl stop ionctl-dashboard; sudo /usr/local/bin/ionctl display dashboard --rotate 60 --experimental --fps 15 --cpu-rgb
```

The color follows a gradient: blue (<=40°C), cyan (55°C), green (62°C),
amber (70°C), red (>=85°C). The CPU package sensor is read twice a second and
smoothed over 8 seconds (`--rgb-smoothing N`, 0 = raw), because bursty load
moves it by 20°C within a second. A separate thread updates the LEDs up to 15
times per second and only writes changed colors, so they fade instead of
switching. If the reading is absent or invalid, the LEDs fade to black, not a
misleading cold color. This is an indicator, not a fan-speed or pump
controller. Lighting failures do not stop LCD telemetry.

Add `--gpu-rgb` to show the same color on the RTX 3060 (see
[Motherboard and NVIDIA](#motherboard-and-nvidia)).

No save command is sent to the ring or fans, and none is known. Whether their
firmware stores colors by itself has not been tested: after a full power-off,
check whether the ring starts in its last color before the dashboard runs.

Choose specific LEDs with `--rgb-zone ring` or `--rgb-zone fans`, and
optionally set `--rgb-brightness 128` (0–255). If the broadcast lighting
write is accepted but does not visibly change the fans, test the individual
port using `rgb set 0000FF --zone fans --port 1 --experimental`; if that works,
use `--cpu-rgb --rgb-port 1` for the live dashboard. The OpenRGB service keeps
the motherboard headers static.

For boot persistence install the updated dashboard service, then add a
systemd drop-in to opt in:

```fish
sudo install -m 644 systemd/ionctl-dashboard.service /etc/systemd/system/ && sudo mkdir -p /etc/systemd/system/ionctl-dashboard.service.d && printf '[Service]\nEnvironment="ION_RGB_ARGS=--cpu-rgb --gpu-rgb"\n' | sudo tee /etc/systemd/system/ionctl-dashboard.service.d/cpu-rgb.conf >/dev/null && sudo systemctl daemon-reload && sudo systemctl restart ionctl-dashboard
```

If the previous experimental standalone cooler RGB service was enabled,
disable it to avoid a redundant static color at boot:
`sudo systemctl disable ionctl-cooler-rgb`.
To disable CPU lighting, remove the drop-in and reload/restart the dashboard.
Check logs with `journalctl -u ionctl-dashboard -b --no-pager`.

Fan speed recommendation: [cooling research](cooling.md).

## Automatic startup

Only enable the optional service **after physical validation**. It runs before
the dashboard, using the same installed executable, so the two processes do
not contend for the device. It is pulled in whenever the dashboard starts.
It does not save to firmware; it reapplies the configured color at startup.

```fish
sudo install -m 644 systemd/ionctl-cooler-rgb.service /etc/systemd/system/ && sudo systemctl daemon-reload && sudo systemctl enable ionctl-cooler-rgb && sudo systemctl restart ionctl-dashboard
```

Set `ION_RGB_COLOR=RRGGBB` in `/etc/default/ionctl-cooler-rgb` to change the
default. To disable: `sudo systemctl disable ionctl-cooler-rgb`.
Check `journalctl -u ionctl-cooler-rgb -b --no-pager`.

## Motherboard and NVIDIA

The existing `ionctl-msi-rgb` service discovers exact device names at runtime,
sets the MSI MAG Z690 TORPEDO using OpenRGB static mode, and sets the Gigabyte
RTX 3060 EAGLE OC V2 using direct mode (static is unsupported on this GPU).
Both modes were physically reported working by the owner. The cooler is not
listed as an OpenRGB controller; its LEDs are controlled directly by ionctl.

```fish
sudo install -m 755 scripts/ionctl-msi-rgb /usr/local/libexec/ && sudo install -m 644 systemd/ionctl-msi-rgb.service /etc/systemd/system/ && sudo systemctl daemon-reload && sudo systemctl enable --now ionctl-msi-rgb
```

### Live GPU color

`--gpu-rgb` drives the RTX 3060 EAGLE OC V2 directly, without OpenRGB. It is
matched by its exact PCI identity (10de:2504, subsystem 1458:4072) and its
controller's probe reply at address 0x63 on "NVIDIA i2c adapter 1"; the
display buses are never opened. The color packet is `40 R G B`, one I2C
transaction per byte (about 5 ms in total), as used by OpenRGB. The persistent
save command (`AA`) is never sent. The driver busy-waits during each transaction,
so the GPU is updated at most 7.5 times per second. The color is rewritten every 10 seconds even
when unchanged, so it takes over from the static color set at boot.
