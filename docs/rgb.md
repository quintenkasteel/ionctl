# RGB integration

Target devices: MSI Mystic Light 1462:7d32 (MAG Z690 TORPEDO) and MasterLiquid Ion 2516:0208. Default requested color: static blue 0000FF.

## MSI
Use an OpenRGB release explicitly supporting this board. Run `openrgb --list-devices` and verify the exact board and available Static mode before using `openrgb --device <verified index> --mode static --color 0000FF`. Do not force detection or reuse another board's profile. Device indices can change between boots. Do not enable unattended writes until the board and attached zones have been tested.

## Ion
No verified RGB write protocol yet. Capture official MasterCTRL USB traffic with USBPcap/Wireshark on Windows, changing only lighting: static red, green, blue, off, then ring and fan zones separately if supported. Preserve full setup packets, interface, endpoint, report IDs, lengths, responses and firmware version. Compare repeated captures to isolate RGB fields and checksums. Never replay initialization, firmware, pump or fan-speed commands. Require exact descriptor and device identity, a verified lighting-only allowlist, and hardware validation before enabling writes.

Keep RGB startup independent of the LCD service. No unverified RGB commands are implemented or automatically sent.
