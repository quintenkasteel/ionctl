# MasterLiquid 360 Ion USB protocol research

## Evidence levels

- **Observed**: user-provided 2516:0208 descriptors, 344-byte HID report
  descriptor and feature GET results (sanitized; no device serial).
- **Static-confirmed**: inspected actual vendor executable, followed function,
  descriptor mapping and transport call paths. This establishes what MasterCTRL
  sends, not how the cooler behaves on Linux.
- **Owner hardware-validated**: LCD image/dashboard streaming, brightness, and
  rotation. Software rotation of 60° aligns the owner’s mounted display.
- **Not hardware-tested**: new RGB settings; see [RGB integration](rgb.md).
  No attached Ion in the build environment.

## Vendor software acquisition

From https://sfcc.coolermaster.com/en-global/masterctrl.html, version 1.5.2.246
(2026-12-24), download link https://coolermaster.egnyte.com/dd/hwdy8rVcX4Vx.
The official ZIP was downloaded and unpacked without executing the Windows installer.
ZIP SHA256: `01d694221140d128e8c4c727a20fd4d92b903c6e0b2601f99d1e2a50ab3b6e0c`.
EXE SHA256: `598466a79ea530d9a5fe73fe2bb46e22b55cfed96278f020db8e8403551fde9f`.

The WiX Burn launcher has CABs at byte offsets 502272 and 33965616.
The second CAB contains the MSI and five cabinet payloads. Its a2/cab2.cab
contains CMAgent.exe, the native device-control executable.
CMAgent.exe SHA256: `64d661d6fc8cafffc81a6b03d472a81c8f0a45b7592be1161c0b4e4e2bd40b1e`.
The vendor files and original disassembly are deliberately not redistributed.
The hashes identify the inspected sample; Authenticode chain was not verified.

## USB interfaces (observed)

| Interface | Class | Endpoint(s) |
|---|---|---|
| 0 | HID | 0x02 interrupt OUT, 0x82 interrupt IN, 256-byte max packets |
| 1 | Vendor, subclass 1 protocol 0 | 0x01 bulk OUT, 512-byte max packets |
| 2 | DFU | No endpoints; excluded |

Feature request tuples (static-confirmed): SET_FEATURE bmRequestType 0x21,
bRequest 0x09, wValue 0x0300 + report ID, wIndex 0. GET_FEATURE uses
0xA1, 0x01, same wValue/wIndex. Linux accesses it via the kernel hidraw API.
Both request buffers include report ID. Vendor wrapper uses 1-second timeout.

## Display reports

All display fields are in vendor usage page FFFB, collection 01. The report
IDs below are for the observed descriptor only.

| ID | HID usage | Length including ID | Semantics | Evidence |
|---|---|---:|---|---|
| 14 | 20 | 22 | Get capabilities (TLV) | Observed, static-confirmed |
| 15 | 21 | 2 | Display mode: 0 off, 1 on | Observed, static-confirmed |
| 16 | 22 | 2 | LCD subcommand | Not used; do not guess values |
| 17 | 23 | 2 | Brightness (0-100) | Observed, static-confirmed |
| 18 | 24 | 2 | Rotation enum 1/2/3/4 (0/90/180/270°) | Observed, static-confirmed |
| 02 | FFFF:41 | 2 | Global output command, payload 03 = keepalive | Static-confirmed; only in streaming |

Native setter accepts a single byte with report ID: e.g. `17 50` for 80%,
`18 02` for 90°. Axis orientation relative to the installed panel requires
physical test. Native rotation isn't 30-degree increments.

## Capabilities

Observed `14 01 02 00 01 02 01 01 03 02 e0 01 04 02 e0 01 05 01 01 06 01 1e`

| Tag | Length | Value |
|---|---:|---|
| 01 | 2 | mode list 0,1 |
| 02 | 1 | bulk interface 1 |
| 03 | 2 | width 480, little-endian |
| 04 | 2 | height 480, little-endian |
| 05 | 1 | RGB565 format 1 |
| 06 | 1 | max FPS 30 |

The driver refuses writes if the entire observed capability set differs.

## Bulk display streaming

MasterCTRL creates LCDSSRTransporter for the exact VID/PID with interface 1 and
endpoint 1. Each frame is sent as two separate bulk transfers:
1. `0c 80 00 00 00 00 00 00 00 00 00 00` (12 bytes).
2. Raw RGB565 little-endian pixels, 480 x 480 x 2 = 460800 bytes.

The vendor conversion takes BGR source bytes and scales channel values
using integer division by 255 (5/6/5 bits); stores a native little-endian
16-bit word. Our RGB source conversion produces the equivalent words.
The assumed raster origin is conventional row-major top-left; validate using
an asymmetric test image. There is no upload to firmware or persistent flash.
Keepalive `02 03` is the explicit vendor keepalive; host cadence of 1 second
and frame rate of 5 FPS (max 15) are conservative choices, not captured timings.

## Reproducible static evidence

Addresses below are VAs in the identified CMAgent.exe (base 0x140000000).
Use GNU objdump -d -M intel with --start-address and --stop-address.
These references describe behavior, not copied vendor code.

| VA/path | Evidence |
|---|---|
| 0x1402352cd–0x14023543d | FFFB usages 20…24 mapped to internal slots 28…2C |
| 0x140250483–0x14025052d | Feature slots 28,29,2B,2C assigned to fields 2D0,2DC,2E8,30C; output slot 2A to 300 |
| 0x14025deb0–0x14025e947 | GetCapabilities reads 22 bytes, parses TLV 1–6, RGB565 string for tag5 |
| 0x14024f14e–0x14024f16a | Tag6 field associated with max-fps |
| 0x14025efd0–0x14025f610 | SetDisplayMode forms two bytes; maps nonzero to 1 |
| 0x14025fc90–0x1402602af | SetBrightness forms 2-byte buffer from report field 2EC and supplied value |
| 0x1402602b0–0x1402608cf | SetRotation forms 2-byte buffer from report field 310 and supplied enum |
| 0x140250e3a–0x140250e9f | UI angle converted to native rotation enum 1…4 |
| 0x140250034–0x140250099 | Supported native angle array 0,90,180,270 |
| 0x140359d90 -> 0x14035bb10 | Feature write wrapper / libusb SET_FEATURE |
| 0x140359e30 -> 0x14035bbb0 | Feature read wrapper / libusb GET_FEATURE |
| 0x140256d2e–0x140256df4 | Explicit 2516:0208 LCD transporter constructor, interface=1 endpoint=1 |
| 0x140403290–0x1404033d9 | Two separate bulk transfers: header and raw data |
| 0x14035bc60–0x14035bd07 | libusb bulk transfer wrapper |
| 0x140400ef1–0x140400f4b | RGB565 packing and fixed 16-bit little-endian store |
| 0x140400e0c, 0x140405ad3 | 0x70800 raw RGB565 frame length |
| 0x14023b128–0x14023b15f | usage 0x41 mapped to global command slot 1 |
| 0x14025d974–0x14025d989 | SendKeepAlive resolves global output slot 1 |
| 0x14025db36–0x14025dba0 | SendKeepAlive sends report ID and payload 03 |

## Hardware validation checklist

1. Run list/info. Compare brightness, rotation and mode with supplied fixture.
2. With normal cooling monitoring active, change brightness to 75 then restore 80.
3. Set rotation to 0; check orientation, then restore 90 if needed.
4. Render an asymmetric pattern and verify RGB colors. Run streaming for 10 seconds.
5. Check native rotation plus software rotation using the preview; adjust sign
   and angle as needed. Ensure the display stops streaming normally after Ctrl-C.
6. If blank or scrambled, stop and capture MasterCTRL in a Windows VM using USBPcap
   and Wireshark. Capture one brightness change, one rotation change and a brief
   still-image stream. Share only device traffic; redact identifiers.
7. Test restart, suspend/resume and long-duration streaming; these have not been
   validated. Do not rely on this tool for fan/pump control.
