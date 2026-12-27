# MegaStrike HE Studio Companion App

Cross-platform native Rust desktop app (**Linux, Windows, macOS**) for Keychron Hall-effect mice (currently supporting the **Keychron G6 HE 8K**, with openness to adding other models like the **G24 HE**). See the [root README](../README.md) for the full project overview and prerequisites.

## Features

1. **Overview & Firmware Manager**
   - Reads live mouse DPI, active DPI stage, polling rate (`125-8000 Hz`), battery %, debounce, firmware version, and LMB/RMB actuation distances over HID.
   - Embeds only original open-source firmware cave code (`assets/custom_cave_v1011.bin`, compiled from `../fw_patch/custom_fw.c`) and patches a user-supplied stock `v1.0.11+0` `.bin` locally.
   - Supports backing up stock firmware from the mouse's inactive slot, flashing custom firmware over USB (~6 s), and restoring stock `v1.0.11+0`.
   - Keychron Launcher continues to work normally, and the extra MegaStrike HE Studio settings are also saved on the mouse (though not controllable from Keychron Launcher).
2. **Hall Strike (LMB & RMB)**
   - Recommended plug-and-play preset plus custom tuning controls, saved automatically to onboard mouse memory.
   - Live Hall sensor graph, per-click latency log, guided calibrator, and optional audio feedback for blocked clicks and optical fallbacks.
3. **Polar Aim (Experimental)**
   - **Long-Term Benchmark (Primary):** Collects quick 3x8 runs (24 targets) with Polar Aim off across multiple days, pools all runs into a combined baseline, and reports cross-run consistency. Works without custom firmware (with manual DPI fallback when no G6 HE 8K is connected).
   - **Quick Calibration:** Single-session baseline, refine, warmup, and comparison flow.
   - Live mouse DPI sync, game sensitivity converter (`cm/360`), built-in 3D aim trainer, blind A/B testing, and directional comparison charts.

## Building & Running

### Linux
```bash
# Requires libhidapi and libudev development libraries
cd megastrike-he-studio
cargo run --release
```
*(Requires read/write permission on the mouse's `/dev/hidraw*` nodes via udev rule or ACL.)*

### Windows / macOS
```bash
cd megastrike-he-studio
cargo build --release
```
`hidapi` uses native Win32 HID on Windows and IOKit HID on macOS automatically, with no extra drivers needed.

## Publishing on GitHub (Copyright Hygiene)
- **Never commit** `keychron-g6-he-8k-*.bin`, `bootloader-*.bin`, or `custom-g6he-*.bin` (which contain Keychron's copyrighted stock firmware).
- `.gitignore` excludes stock and patched `.bin` images while keeping original source code and `assets/custom_cave_v1011.bin`.
