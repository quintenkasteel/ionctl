# Balanced radiator cooling recommendation

This is an advisory profile for the MasterLiquid 360 Ion with three Mobius
120P ARGB fans, particularly on the owner's Intel Core i9-14900K. It is not a
measured optimum, a manufacturer-specified curve, or a temperature safety
guarantee. Actual airflow, room temperature, case, processor power and
PWM-to-RPM relationship determine the appropriate tuning.

## Evidence

- [Cooler Master product specifications](https://www.coolermaster.com/en-us/products/masterliquid-360-ion.html):
  three 120 mm fans, 4-pin PWM, nominal 0–2400 RPM (+/-10%), 75.2 CFM max
  per fan, maximum pressure 3.63 mm H2O. The pump is a separate component.
- [Cowcotland independent radiator test](https://www.cowcotland.com/articles/4372-5/cooler-master-masterliquid-360-ion-un-ecran-et-de-nombreuses-possibilites-logicielles.html):
  in its Ryzen 5800X setup, limiting fans to 2000 RPM reduced noise and cost
  approximately 1°C; the reviewer suggested a substantial region around
  1500–1600 RPM. This is not a 14900K measurement.
- [Intel i9-14900K specifications](https://www.intel.com/content/www/us/en/products/sku/236773/intel-core-i9-processor-14900k-36m-cache-up-to-6-00-ghz/specifications.html):
  processor maximum turbo power 253 W, Tjunction 100°C. Do not treat
  Tjunction as an intended sustained operating temperature.
- [MSI MAG Z690 TORPEDO manual, page 30](https://download-2.msi.com/archive/mnu_exe/mb/MAGZ690TOMAHAWKWIFI_MAGZ690TORPEDO.pdf):
  Hardware Monitor provides PWM Smart Fan mode, selectable source, four
  curve points and step-up/step-down timing.
- [Hardwareluxx review](https://www.hardwareluxx.de/index.php/artikel/hardware/kuehlung/64137-cooler-master-masterliquid-360-ion-im-test-flaggschiff-modell-mit-lcd-premiere.html?start=4):
  the fans and their lighting can alternatively be connected to the
  motherboard for control. Check actual wiring before selecting a header.

## Recommended four-point CPU package curve

| CPU temperature | Suggested PWM | Nominal RPM if linear (illustrative) |
|---|---:|---:|
| <=40°C | 35% | 840 |
| 55°C | 50% | 1200 |
| 70°C | 67% | 1608 |
| >=85°C | 100% | 2400 |

Interpolate between the points. PWM duty and RPM are not generally linear;
these RPMs are simply duty multiplied by the specification. Verify fan
tachometer readings and minimum stable RPM before using the profile. Do not
use zero-RPM as the default. Keep the cooler's pump under its existing
firmware/BIOS control. At high load, prioritize cooling over noise, with
full radiator speed from 85°C. Use the Intel-recommended power/thermal
protections; don't change CPU voltage, power limits, or protections for this
curve.

If your radiator fans are actually connected to a motherboard PWM header,
BIOS > Hardware Monitor > select the verified radiator header > PWM > Smart
Fan Mode and configure the four points. Select a CPU temperature source. If
the available timing options permit, use a faster rise and slower decrease
(e.g. ~1s up, 3–5s down) to avoid chasing transient CPU spikes. If the fans are
controlled by the Ion's USB controller, use its documented manufacturer
control interface instead; don't guess the header or write arbitrary
sysfs PWM values. A verified coolant-temperature signal would be an even
better primary input for slow radiator control, with CPU-temperature
override, but this Ion's coolant telemetry is not validated on Linux.

After applying any fan curve, test idle and representative sustained
workloads while observing fan RPM and CPU temperature. If a fan stalls,
temperature continues rising, or there is thermal throttling, revert to
the manufacturer/BIOS default or full radiator speed and investigate cooling.
A single review cannot establish the optimal curve for a particular build.

## Read-only command

```fish
ionctl fan-curve
ionctl fan-curve --temperature 73
```

This command never writes USB or sysfs. It displays the suggested PWM
percentage using linear interpolation. It is independent of CPU-linked RGB,
which is decorative only. No unverified cooling command has been added.
