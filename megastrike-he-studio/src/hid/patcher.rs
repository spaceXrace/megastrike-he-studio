//! Open-source binary patcher for Keychron G6 HE 8K stock `v1.0.11+0`.
//!
//! ZERO Keychron proprietary firmware bytes are included in this repository or binary.
//! Only our original open-source Cortex-M33 cave code (`assets/custom_cave_v1011.bin`,
//! compiled from `fw_patch/custom_fw.c`) is embedded and applied cleanly onto the
//! user's own stock `v1.0.11+0` firmware dump.

use crate::hid::protocol::{ClickIntentConfig, PureVectorConfig};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const BASE_VMA: u32 = 0x2000_0800;
const CAVE_VMA: u32 = 0x2000_0820;
const CAVE_MAX: usize = 0x07E0;

// Stock v1.0.11+0 hook targets & expected original bytes
const HOOK_HALL_SAMPLE_VA: u32 = 0x2001_E412;
const HOOK_HALL_SAMPLE_ORIG: [u8; 16] = [
    0x86, 0x4A, 0x22, 0xF8, 0x14, 0x30, 0x4F, 0xF6, 0xFF, 0x72, 0x84, 0x4B, 0x23, 0xF8, 0x14, 0x80,
];
const HOOK_HALL_PRESS_VA: u32 = 0x2001_DD9C;
const HOOK_HALL_PRESS_ORIG: [u8; 4] = [0x10, 0xB5, 0x03, 0x46];

const HOOK_FAST_SCAN_VA: u32 = 0x2001_DF28;
const HOOK_FAST_SCAN_ORIG: [u8; 4] = [0x4F, 0xF4, 0x00, 0x70];
const HOOK_FAST_SCAN_256US: [u8; 4] = [0x4F, 0xF4, 0x80, 0x70];

const HOOK_OPTICAL_ENABLE_VA: u32 = 0x2001_DF04;
const HOOK_OPTICAL_ENABLE_ORIG: [u8; 4] = [0x04, 0x4B, 0x18, 0x7D];
const HOOK_OPTICAL_ENABLE_ON: [u8; 4] = [0x01, 0x20, 0x70, 0x47]; // movs r0, #1; bx lr

const HOOK_PAW_VTABLE_VA: u32 = 0x2005_274C;
const HOOK_PAW_VTABLE_ORIG: [u8; 4] = 0x2001_9A45u32.to_le_bytes();

const HOOK_CMD6B_JTAB_VA: u32 = 0x2002_08E0;
const HOOK_CMD6B_JTAB_ORIG: [u8; 4] = 0x2001_F6CBu32.to_le_bytes();

const HOOK_HEAP_END_VA: u32 = 0x2002_66E0;
const HOOK_HEAP_END_ORIG: [u8; 4] = 0x2007_FC00u32.to_le_bytes();
const HOOK_HEAP_END_NEW: [u8; 4] = 0x2007_F800u32.to_le_bytes();

const VER_STR_OFF: usize = 0x54BB6;

pub const STOCK_V1011_SHA256: &str =
    "b798d5e38d9288175061eef91545e1c05a54b565ce670db8735db384757811b8";

static EMBEDDED_CAVE_BIN: &[u8] = include_bytes!("../../assets/custom_cave_v1011.bin");
static EMBEDDED_CAVE_JSON: &str = include_str!("../../assets/custom_cave_v1011.json");

#[derive(Debug, Clone, Deserialize)]
pub struct CaveSymbols {
    pub hook_hall_sample_trampoline: u32,
    pub hook_hall_press: u32,
    pub hook_paw_read_burst: u32,
    pub cmd6b_trampoline: u32,
    pub g_defaults: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CaveAssets {
    pub base_vma: u32,
    pub cave_vma: u32,
    pub cave_size: usize,
    pub symbols: CaveSymbols,
}

impl CaveAssets {
    pub fn load_embedded() -> Result<Self, String> {
        serde_json::from_str(EMBEDDED_CAVE_JSON).map_err(|e| format!("bad cave manifest: {e}"))
    }
}

#[derive(Debug, Clone)]
pub struct PatchOptions {
    pub version_patch: u16, // e.g. 13 => "1.0.13+0"
    pub fast_scan_256us: bool,
    pub ci_cfg: ClickIntentConfig,
    pub pv_cfg: PureVectorConfig,
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    let d = h.finalize();
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn encode_thumb2_branch(pc_va: u32, target_va: u32, link: bool) -> Result<[u8; 4], String> {
    let offset = (target_va & !1) as i64 - (pc_va as i64 + 4);
    if offset % 2 != 0 || !(-(1 << 24)..(1 << 24)).contains(&offset) {
        return Err(format!("Branch out of range: 0x{pc_va:08x} -> 0x{target_va:08x}"));
    }
    let imm24 = ((offset >> 1) as u32) & 0x00FF_FFFF;
    let s = (imm24 >> 23) & 1;
    let i1 = (imm24 >> 22) & 1;
    let i2 = (imm24 >> 21) & 1;
    let imm10 = (imm24 >> 11) & 0x3FF;
    let imm11 = imm24 & 0x7FF;
    let j1 = (!(i1 ^ s)) & 1;
    let j2 = (!(i2 ^ s)) & 1;
    let hw1 = (0xF000 | (s << 10) | imm10) as u16;
    let hw2 = ((if link { 0xD000 } else { 0x9000 }) | (j1 << 13) | (j2 << 11) | imm11) as u16;
    let mut out = [0u8; 4];
    out[0..2].copy_from_slice(&hw1.to_le_bytes());
    out[2..4].copy_from_slice(&hw2.to_le_bytes());
    Ok(out)
}

fn patch_checked(img: &mut [u8], va: u32, expected: &[u8], repl: &[u8], label: &str) -> Result<(), String> {
    let off = (va - BASE_VMA) as usize;
    if off + expected.len() > img.len() {
        return Err(format!("{label}: offset out of bounds"));
    }
    if &img[off..off + expected.len()] != expected {
        return Err(format!(
            "{label} mismatch @ 0x{va:08x} — make sure you selected the stock v1.0.11+0 firmware!"
        ));
    }
    img[off..off + repl.len()].copy_from_slice(repl);
    Ok(())
}

/// Apply our open-source Click Intent + PureVector payload onto a stock `v1.0.11+0` firmware image.
pub fn build_patched_firmware(stock_bin: &[u8], opts: &PatchOptions) -> Result<Vec<u8>, String> {
    if stock_bin.len() < 0x5A368 {
        return Err(format!("Firmware too small ({} B); expected stock v1.0.11+0 (~369,721 B).", stock_bin.len()));
    }
    let magic = u32::from_le_bytes([stock_bin[0], stock_bin[1], stock_bin[2], stock_bin[3]]);
    if magic != 0x96F3_B83D {
        return Err("Not a valid MCUboot firmware image (bad magic)".into());
    }
    let assets = CaveAssets::load_embedded()?;
    if EMBEDDED_CAVE_BIN.len() > CAVE_MAX {
        return Err("Embedded cave exceeds 2,016 B".into());
    }

    // Prepare mutable cave copy and bake user's Click Intent + PureVector configs into g_defaults
    let mut cave = EMBEDDED_CAVE_BIN.to_vec();
    let def_off = ((assets.symbols.g_defaults & !1) - CAVE_VMA) as usize;
    if def_off + 4 + 24 + 40 > cave.len() {
        return Err("g_defaults offset out of cave bounds".into());
    }
    let cfg_magic = u32::from_le_bytes([cave[def_off], cave[def_off + 1], cave[def_off + 2], cave[def_off + 3]]);
    if cfg_magic != 0x4346_4731 {
        return Err(format!("Unexpected g_defaults magic 0x{cfg_magic:08x}"));
    }
    cave[def_off + 4..def_off + 28].copy_from_slice(&opts.ci_cfg.to_bytes());
    cave[def_off + 28..def_off + 68].copy_from_slice(&opts.pv_cfg.to_bytes());

    let mut img = stock_bin.to_vec();
    let cave_off = (CAVE_VMA - BASE_VMA) as usize; // 0x20
    if img[cave_off..cave_off + CAVE_MAX].iter().any(|&b| b != 0) {
        return Err("Base image header padding 0x20..0x800 is not zero — is this already patched?".into());
    }
    img[cave_off..cave_off + cave.len()].copy_from_slice(&cave);

    // 1. Hall sample tap (BL + 6 NOPs)
    let bl_sample = encode_thumb2_branch(HOOK_HALL_SAMPLE_VA, assets.symbols.hook_hall_sample_trampoline, true)?;
    let mut tap_repl = [0u8; 16];
    tap_repl[0..4].copy_from_slice(&bl_sample);
    for i in 0..6 {
        tap_repl[4 + i * 2..6 + i * 2].copy_from_slice(&[0x00, 0xBF]);
    }
    patch_checked(&mut img, HOOK_HALL_SAMPLE_VA, &HOOK_HALL_SAMPLE_ORIG, &tap_repl, "Hall sample tap")?;

    // 2. Hall press Click Intent gate
    let bw_press = encode_thumb2_branch(HOOK_HALL_PRESS_VA, assets.symbols.hook_hall_press, false)?;
    patch_checked(&mut img, HOOK_HALL_PRESS_VA, &HOOK_HALL_PRESS_ORIG, &bw_press, "Hall press Click Intent")?;

    // 3. Optional 256 us (3.9 kHz) fast scan boost
    if opts.fast_scan_256us {
        patch_checked(&mut img, HOOK_FAST_SCAN_VA, &HOOK_FAST_SCAN_ORIG, &HOOK_FAST_SCAN_256US, "Fast scan 256us")?;
    }

    // 3b. Keep MagOptic optical switch strobe active in Magnetic mode for optical fallback
    patch_checked(
        &mut img,
        HOOK_OPTICAL_ENABLE_VA,
        &HOOK_OPTICAL_ENABLE_ORIG,
        &HOOK_OPTICAL_ENABLE_ON,
        "Optical switch fallback strobe",
    )?;

    // 4. PAW3950 PureVector vtable hook
    patch_checked(
        &mut img,
        HOOK_PAW_VTABLE_VA,
        &HOOK_PAW_VTABLE_ORIG,
        &assets.symbols.hook_paw_read_burst.to_le_bytes(),
        "PAW3950 PureVector vtable",
    )?;

    // 5. Vendor HID cmd 0x6B jump table hook
    patch_checked(
        &mut img,
        HOOK_CMD6B_JTAB_VA,
        &HOOK_CMD6B_JTAB_ORIG,
        &assets.symbols.cmd6b_trampoline.to_le_bytes(),
        "Vendor HID cmd 0x6B",
    )?;

    // 6. Carve 1 KiB RW SRAM from top of Zephyr heap
    patch_checked(&mut img, HOOK_HEAP_END_VA, &HOOK_HEAP_END_ORIG, &HOOK_HEAP_END_NEW, "Carve 1 KiB SRAM")?;

    // 7. Bump MCUboot header version & app version string so MCUboot selects new slot
    let rev = opts.version_patch.clamp(12, 99);
    img[0x14] = 1;
    img[0x15] = 0;
    img[0x16..0x18].copy_from_slice(&rev.to_le_bytes());
    img[0x18..0x1C].copy_from_slice(&0u32.to_le_bytes());
    let ver_str = format!("1.0.{rev:02}+0");
    if &img[VER_STR_OFF..VER_STR_OFF + 8] != b"1.0.11+0" {
        return Err("Unexpected app version string at 0x54bb6".into());
    }
    img[VER_STR_OFF..VER_STR_OFF + 8].copy_from_slice(ver_str.as_bytes());

    Ok(img)
}
