# MegaStrike HE Studio: Custom Firmware & Companion App for Keychron Hall-Effect Mice

> **Unofficial open-source community project, not affiliated with, endorsed by, or supported by Keychron.**
>
> **Disclaimer:** Unlocking the bootloader and flashing custom firmware **likely voids your manufacturer warranty** and carries a risk of bricking your mouse. This software is provided "AS IS", with no responsibility assumed for bricked or damaged devices. Use at your own risk.

**MegaStrike HE Studio** adds **Hall Strike** (usable `0.10 mm` magnetic actuation without accidental clicks) and **Polar Aim** (an experimental directional sensitivity curve) directly to the **Keychron G6 HE 8K** firmware. Keychron Launcher continues to work normally, and the extra MegaStrike HE Studio settings are also stored on the mouse (though not controllable from Keychron Launcher).

**Supported hardware:** Currently supports the **Keychron G6 HE 8K**. I am open to adding support for other Keychron Hall-effect mice like the **G24 HE**, though I do not have them at the moment.

![MegaStrike HE Studio Overview](docs/screenshots/overview.png)

---

## Hall Strike

Running a Hall-effect mouse at **`0.10 mm` actuation (Setting 1)** is usually impractical: resting your finger too heavily or shifting your grip triggers constant accidental clicks, forcing most people back to `0.40-0.60 mm`.

Hall Strike runs directly on the mouse to make `0.10 mm` actuation usable:
- **20-40 ms faster clicks:** Deliberate clicks fire immediately at `0.10 mm` with zero added delay, beating the physical optical switch by `20-40 ms` on normal clicks (`2-8 ms` on rapid spam).
- **No accidental clicks:** The firmware checks your press speed right before `0.10 mm` and ignores slow finger rests and grip shifts.
- **Optical fallback and instant release:** If you intentionally press softly all the way down, the physical optical switch still registers the click so nothing is missed. Releasing the optical switch releases the button immediately so clicks never stick.
- **Live monitor and audio feedback:** Includes a live sensor graph, a click log showing the latency saved per click, and optional sound cues for blocked clicks and optical fallbacks.
- **2x faster Hall scan rate:** Doubles the mouse's internal magnetic scan rate from `1.95 kHz` to `3.9 kHz` for tighter timing and cleaner speed detection, with negligible battery impact.

![Hall Strike Tab](docs/screenshots/hall_strike.png)

### Recommended Setup (Keychron Launcher)
Before using Hall Strike, configure your G6 HE 8K once in **Keychron Launcher**:
1. Switch LMB & RMB to **Magnetic Trigger**
2. Set Actuation Point to **`0.10 mm` (Setting 1)**
3. Turn **Rapid Trigger OFF** *(recommended, since Hall Strike handles instant release through the optical switch)*

MegaStrike HE Studio checks these settings live and shows green confirmation pills when configured.

---

## Polar Aim (Experimental)

**Polar Aim** slightly adjusts mouse sensitivity by movement direction directly on the sensor. MegaStrike HE Studio includes a built-in 3D aim trainer synced to your mouse DPI and in-game sensitivity, plus a blind A/B test to verify whether a curve actually helps.

There are two modes:
- **Long-Term Benchmark (Primary):** Keeps Polar Aim completely off and lets you log quick 3x8 runs (24 targets) spread over several days. Pooling multiple runs over time gives a much cleaner baseline and measures whether your directional bias is actually consistent across sessions before changing anything. **This mode works without custom firmware**, so you can start collecting your multi-day baseline right now even before flashing is possible.
- **Quick Calibration:** A single-session baseline and refine flow if you just want a fast test.

In my testing, short single-session calibration (even with a refine pass) was too noisy. Single calibration runs can look promising, like this run reducing angle spread from **97.8% to 11.5%** and cutting median time-to-kill by **54 ms**:

![Polar Aim Calibration Highlight](docs/screenshots/polar_aim_highlight.png)

However, the technique is unproven and did not reproducibly improve my aim. In the built-in blind A/B test (which alternates ON and OFF across matched targets to cancel out warmup and placebo effects), Polar Aim actually performed worse than raw aim for me:

![Polar Aim Blind A/B Result](docs/screenshots/polar_aim_blind_ab.png)

Polar Aim is **Off** by default after flashing. If you want to try it, start with **Long-Term Benchmark** over a few days and check any resulting curve with the blind A/B test. Ideas, feature requests, and pull requests for a better algorithm are welcome.

---

## Prerequisites & Installation

> **No proprietary Keychron firmware binaries are bundled in this repository.** MegaStrike HE Studio ships only original open-source Cortex-M33 firmware code (`fw_patch/custom_fw.c` -> `megastrike-he-studio/assets/custom_cave_v1011.bin`) and patches your own stock **`v1.0.11+0`** base image locally.

### 1. Bootloader Requirement
The stock G6 HE 8K bootloader enforces firmware signature checks, and there is currently **no public method to install an unsigned bootloader**.

For now, running custom firmware depends on Keychron officially allowing custom firmware on the G6 HE 8K, as they do on some of their other products. **If you are interested in running MegaStrike HE Studio, do not upgrade your mouse's firmware past `v1.0.11+0`**, as newer updates may block future options and the current patcher only supports `v1.0.11+0`.

Even without custom firmware, you can still build and run MegaStrike HE Studio today to start logging your multi-day **Polar Aim Long-Term Benchmark** baseline.

### 2. Build & Run MegaStrike HE Studio
Requires Rust (`cargo`), `libhidapi` / `libudev` on Linux, and read/write permissions on the mouse's `/dev/hidraw*` device (udev rule for VID `3434`).

```bash
cd megastrike-he-studio
cargo build --release
./target/release/megastrike-he-studio
```

### 3. Flash Custom Firmware (USB Cable Required)
1. Connect the G6 HE 8K directly via **USB cable** (not the 2.4 GHz wireless dongle).
2. In **Overview -> Firmware**, load your stock **`v1.0.11+0`** `.bin` (or click **Backup Stock From Mouse...** if already running custom FW).
3. Click **Install Custom Firmware** (~6 seconds over USB). Your mouse reboots automatically; the inactive slot retains factory `v1.0.11+0` for recovery.

> **Future Keychron Firmware Updates:** The binary patcher verifies exact `v1.0.11+0` instruction bytes before patching and safely refuses mismatched newer stock releases rather than corrupting your mouse. You can restore stock firmware anytime via **Restore Stock v1.0.11** (including from USB bootloader recovery mode `3434:d002`).

---

## Rebuilding the Firmware Cave From Source (Optional)

`megastrike-he-studio` embeds the pre-compiled open-source cave (`megastrike-he-studio/assets/custom_cave_v1011.bin`, `2,004 / 2,016 bytes`). To recompile it yourself from [fw_patch/custom_fw.c](fw_patch/custom_fw.c) (requires `clang` + `lld` / `llvm-objcopy`):

```bash
python3 build_custom_fw.py \
  --version 1.0.17 \
  --export-cave megastrike-he-studio/assets/custom_cave_v1011.bin \
  -o custom-g6he-v1.0.17.bin
```

---

## Repository Layout

| Path | Description |
|---|---|
| [`megastrike-he-studio/`](megastrike-he-studio/) | Cross-platform Rust (`eframe`/`egui` + `hidapi`) companion app |
| [`fw_patch/`](fw_patch/) | Freestanding Cortex-M33 C firmware hooks (Hall Strike, Optical Fallback, Polar Aim, onboard storage) |
| [`build_custom_fw.py`](build_custom_fw.py) | Compiles `fw_patch/custom_fw.c` into the open-source cave and patches a user-supplied stock `v1.0.11+0` image |
| [`flash_g6he.py`](flash_g6he.py) | Standalone Python USB HID OTA flasher (supports normal `3434:d09d` & recovery `3434:d002`) |

---

## License & Credits

- Original firmware cave code and MegaStrike HE Studio source code: open-source (see repository license).
- Bundled display font: **Alpenkreuzer** (SIL Open Font License 1.1, see [`megastrike-he-studio/assets/Alpenkreuzer-OFL.txt`](megastrike-he-studio/assets/Alpenkreuzer-OFL.txt)).
- Keychron and G6 HE are trademarks of Keychron; referenced solely for hardware compatibility.
