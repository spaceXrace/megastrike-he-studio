# MegaStrike HE Studio: Custom Firmware & Companion App for Keychron Hall-Effect Mice

[![Watch the MegaStrike HE Studio Demo on YouTube](https://img.youtube.com/vi/E6rxcgimVR4/maxresdefault.jpg)](https://youtu.be/E6rxcgimVR4)

<p align="center"><a href="https://youtu.be/E6rxcgimVR4"><strong>▶ Watch the Demo Video on YouTube</strong></a></p>

> **Unofficial open-source community project, not affiliated with, endorsed by, or supported by Keychron.**
>
> **Disclaimer:** Unlocking the bootloader and flashing custom firmware **likely voids your manufacturer warranty** and carries a risk of bricking your mouse. This software is provided "AS IS", with no responsibility assumed for bricked or damaged devices. Use at your own risk.

**MegaStrike HE Studio** adds **Hall Strike** (usable `0.10 mm` magnetic actuation without accidental clicks), **SUPERSNIPE** (hair-trigger actuation all the way down to `10 µm` / `0.01 mm`), and **Polar Aim** (a personalized directional sensitivity curve with multi-day calibration) directly to the **Keychron G6 HE 8K** firmware. Keychron Launcher continues to work normally, and MegaStrike HE Studio's settings are stored directly on the mouse.

**Supported hardware:** Currently supports the **Keychron G6 HE 8K**. I am open to adding support for other Keychron Hall-effect mice like the **G24 HE**, though I do not have them at the moment.

![MegaStrike HE Studio Overview](docs/screenshots/overview.png)

---

## Hall Strike

Running a Hall-effect mouse at **`0.10 mm` actuation (Setting 1)** is usually impractical: resting your finger too heavily or shifting your grip triggers constant accidental clicks, forcing most people back to `0.40–0.60 mm`.

Hall Strike runs directly on the mouse to make ultra-shallow magnetic actuation usable:
- **Zero-delay deliberate clicks:** Deliberate clicks fire immediately at the magnetic actuation point with zero added delay, beating the physical optical switch by `10–40 ms` on normal clicks (`2–8 ms` on rapid spam).
- **Click suppression (no accidental clicks):** The firmware measures your press velocity right before actuation and blocks slow finger rests and grip shifts.
- **Optical fallback & instant release:** If you intentionally press softly all the way down, the physical optical switch still registers the click so nothing is missed. Releasing the optical switch releases the button immediately so clicks never stick.
- **Live monitor & audio feedback:** Includes a live sensor oscilloscope, a click log showing exact latency saved per click, and optional sound cues for blocked clicks and optical fallbacks.
- **2x faster Hall scan rate:** Doubles the mouse's internal magnetic scan rate from `1.95 kHz` to `3.9 kHz` for tighter timing and cleaner speed detection, with negligible battery impact.

### Deliberate Clicks (Hall Trigger)
![Hall Strike Deliberate Clicks](docs/screenshots/hall_strike.png)

### Click Suppression (Blocked Slow Finger Rests)
![Hall Strike Click Suppression](docs/screenshots/click_suppression.png)

### Optical Fallback (Intentional Soft Presses)
![Hall Strike Optical Fallback](docs/screenshots/optical_fallback.png)

---

## SUPERSNIPE

Because Hall Strike's click-intent detection reliably filters out resting fingers and grip shifts, MegaStrike HE Studio can push magnetic actuation far below Keychron Launcher's `0.10 mm` limit — down to **`0.02 mm` (`20 µm`)** with the one-click **SUPERSNIPE Recommended** preset, and all the way down to just **`0.01 mm` (`10 µm`)** in Custom tuning.

- **Sub-`0.10 mm` firmware override:** Works without touching your Keychron Launcher settings (`0.10 mm` Setting 1 stays untouched).
- **Auto-scaled speed window:** Automatically widens the impulse gate for shallower depths to block ADC noise and resting finger tremors while keeping deliberate clicks instant.

### Recommended Setup (Keychron Launcher)
Before using Hall Strike or SUPERSNIPE, configure your G6 HE 8K once in **Keychron Launcher**:
1. Switch LMB & RMB to **Magnetic Trigger**
2. Set Actuation Point to **`0.10 mm` (Setting 1)**
3. Turn **Rapid Trigger OFF** *(recommended, since Hall Strike handles instant release through the optical switch)*

MegaStrike HE Studio checks these settings live and warns you if anything needs adjustment.

---

## Polar Aim

**Polar Aim** applies a smooth 16-direction sensitivity curve directly on the mouse sensor to compensate for natural directional overshoot and undershoot. MegaStrike HE Studio includes an integrated 3D aim calibration trainer synced to your live mouse DPI and in-game sensitivity, multi-day statistics, and a built-in blind A/B test.

### Integrated Aim Calibration
![Integrated Aim Calibration](docs/screenshots/aim_calibration.png)

### Multi-Day Calibration (Long-Term Benchmark)
Single-session aim measurements are noisy, so Polar Aim is built around **multi-day calibration**:
- **Long-Term Benchmark (Recommended):** Keeps Polar Aim off while you log quick 3×8 runs (24 targets) spread across multiple days. Pooling sessions over time separates your real, repeatable directional bias from day-to-day noise and tracks cross-run consistency before generating a curve. **Works without custom firmware**, so you can start building your multi-day baseline right away.
- **Quick Calibration:** A single-session baseline and refine flow for fast testing.

![Polar Aim Long-Term Stats](docs/screenshots/polar_aim_stats.png)

### Why Multi-Day Calibration & Blind A/B Testing Matter
Earlier testing with short single-session **Quick Calibration** showed how misleading one-off runs can be — a curve could look amazing in one run, tightening angle spread from **97.8% to 11.5%** and cutting median time-to-kill by **54 ms**:

![Quick Calibration Highlight Run](docs/screenshots/polar_aim_highlight.png)

…yet perform worse than raw aim in another run under the built-in **Blind A/B test** (which alternates ON and OFF across matched targets to eliminate warmup and placebo effects):

![Polar Aim Blind A/B Testing](docs/screenshots/polar_aim_blind_ab.png)

Multi-day calibration is designed to solve that exact problem by fitting your curve only to directional patterns that hold up across days, and the built-in Blind A/B test lets you objectively verify whether your personalized curve genuinely improves your aim. Polar Aim is **Off** by default after flashing — ideas, feedback, and pull requests are welcome.

---

## Prerequisites & Installation

> **No proprietary Keychron firmware binaries are bundled in this repository.** MegaStrike HE Studio ships only original open-source Cortex-M33 firmware code (`fw_patch/custom_fw.c` → `megastrike-he-studio/assets/custom_cave_v1011.bin`) and patches your own stock `v1.0.11+0` image locally.

### 1. Bootloader Unlocking
Running custom firmware requires waiting for Keychron to enable bootloader unlocking on the G6 HE 8K. **Do not update your mouse's firmware** in case they don't (and because the current patcher targets stock `v1.0.11+0`).

*(You can still build and run MegaStrike HE Studio without custom firmware to start logging your multi-day **Polar Aim** calibration baseline.)*

### 2. Download or Build & Run
Download a pre-built archive for Linux, Windows, or macOS from the [GitHub Releases](https://github.com/spaceXrace/megastrike-he-studio/releases) page, or build from source.

Building from source requires Rust (`cargo`), `libhidapi` / `libudev` on Linux, and read/write permissions on `/dev/hidraw*` (udev rule for VID `3434`):

```bash
cd megastrike-he-studio
cargo build --release
./target/release/megastrike-he-studio
```

### 3. Flash Custom Firmware (USB Cable Required)
1. Connect the G6 HE 8K via **USB cable** (not the 2.4 GHz wireless dongle).
2. In **Overview → Firmware**, load your stock `v1.0.11+0` `.bin` (or click **Backup Stock From Mouse...** if already running custom FW).
3. Click **Install Custom Firmware** (~6 seconds over USB). You can revert anytime via **Restore Stock v1.0.11** (including from USB recovery mode `3434:d002`).

---

## Rebuilding the Firmware Cave From Source (Optional)

`megastrike-he-studio` embeds the pre-compiled open-source cave (`megastrike-he-studio/assets/custom_cave_v1011.bin`, `2,016 bytes`). To recompile it yourself from [`fw_patch/custom_fw.c`](fw_patch/custom_fw.c) (requires `clang` + `lld` / `llvm-objcopy`):

```bash
python3 build_custom_fw.py \
  --version 1.0.18 \
  --export-cave megastrike-he-studio/assets/custom_cave_v1011.bin \
  -o custom-g6he-v1.0.18.bin
```

---

## Repository Layout

| Path | Description |
|---|---|
| [`megastrike-he-studio/`](megastrike-he-studio/) | Cross-platform Rust (`eframe`/`egui` + `hidapi`) companion app |
| [`fw_patch/`](fw_patch/) | Freestanding Cortex-M33 C firmware hooks (Hall Strike, SUPERSNIPE, Optical Fallback, Polar Aim, onboard storage) |
| [`build_custom_fw.py`](build_custom_fw.py) | Compiles `fw_patch/custom_fw.c` into the open-source cave and patches a user-supplied stock `v1.0.11+0` image |
| [`flash_g6he.py`](flash_g6he.py) | Standalone Python USB HID OTA flasher (supports normal `3434:d09d` & recovery `3434:d002`) |

---

## License & Credits

- Original firmware cave code and MegaStrike HE Studio source code: open-source (see [`LICENSE`](LICENSE)).
- Bundled display font: **Alpenkreuzer** (SIL Open Font License 1.1, see [`megastrike-he-studio/assets/Alpenkreuzer-OFL.txt`](megastrike-he-studio/assets/Alpenkreuzer-OFL.txt)).
- Keychron and G6 HE are trademarks of Keychron; referenced solely for hardware compatibility.
