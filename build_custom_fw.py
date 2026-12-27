#!/usr/bin/env python3
"""Keychron G6 HE 8K — Unified Custom Firmware Builder (Click Intent + PureVector + Live Tune).

Compiles `fw_patch/custom_fw.c` to freestanding Cortex-M33 Thumb-2 machine code,
statically links it into the 2,016-byte executable MCUboot header padding code cave
(`0x20000820..0x20000fff`), verifies every original instruction byte before patching,
and writes a structurally valid unsigned MCUboot image ready for `flash_g6he.py`.

Usage:
    # Build with calibrated Click Intent defaults (and PureVector ready for live cmd 0x6B)
    python3 build_custom_fw.py -o custom-g6he-v1.0.13.bin

    # Build with BOTH Click Intent AND a saved PureVector calibration profile baked in!
    python3 build_custom_fw.py --pv-profile calibration_data/purevector_latest_profile.json -o custom-g6he-v1.0.13.bin

    # Flash to mouse (~6 seconds over USB HID OTA; stock v1.0.11+0 stays untouched for recovery)
    python3 flash_g6he.py flash custom-g6he-v1.0.13.bin
"""

from __future__ import annotations

import argparse
import json
import math
import os
import struct
import subprocess
import sys
import tempfile

BASE_VMA = 0x20000800
CAVE_VMA = 0x20000820
CAVE_SIZE = 0x07E0  # 2,016 bytes (0x20000820..0x20000fff)

# Verified stock v1.0.11+0 patch locations (vaddr -> expected original bytes)
HOOK_HALL_SAMPLE_VA = 0x2001E412  # 16 bytes: stores raw_mv/flt_mv, loads r2=0xffff
HOOK_HALL_SAMPLE_ORIG = bytes.fromhex("864a22f814304ff6ff72844b23f81480")

HOOK_HALL_PRESS_VA = 0x2001DD9C   # 4 bytes: push {r4, lr}; mov r3, r0
HOOK_HALL_PRESS_ORIG = bytes.fromhex("10b50346")

HOOK_FAST_SCAN_VA = 0x2001DF28    # 4 bytes: mov.w r0, #0x200 (512 us)
HOOK_FAST_SCAN_ORIG = bytes.fromhex("4ff40070")
HOOK_FAST_SCAN_256US = bytes.fromhex("4ff48070")  # mov.w r0, #0x100 (256 us = 3906 Hz)

HOOK_OPTICAL_ENABLE_VA = 0x2001DF04  # 4 bytes: is_any_optical_mode_enabled() -> always return 1
HOOK_OPTICAL_ENABLE_ORIG = bytes.fromhex("044b187d")
HOOK_OPTICAL_ENABLE_ON = bytes.fromhex("01207047")  # movs r0, #1; bx lr

HOOK_PAW_VTABLE_VA = 0x2005274C   # 4 bytes: sensor_ops->read_burst = 0x20019a45
HOOK_PAW_VTABLE_ORIG = struct.pack("<I", 0x20019A45)

HOOK_CMD6B_JTAB_VA = 0x200208E0   # 4 bytes: cmd 0x6B jump table = 0x2001f6cb
HOOK_CMD6B_JTAB_ORIG = struct.pack("<I", 0x2001F6CB)

HOOK_HEAP_END_VA = 0x200266E0     # 4 bytes: sys_heap_init end = 0x2007fc00 -> 0x2007f800
HOOK_HEAP_END_ORIG = struct.pack("<I", 0x2007FC00)
HOOK_HEAP_END_NEW = struct.pack("<I", 0x2007F800)

# Version string in stock app info (file offset 0x54bb6, vaddr 0x200553b6)
VER_STR_FILE_OFF = 0x54BB6


# ---------------------------------------------------------------------------
# Thumb-2 Branch & Relocation Encoders
# ---------------------------------------------------------------------------

def encode_thumb2_branch(pc_va: int, target_va: int, link: bool) -> bytes:
    """Encode a 32-bit Thumb-2 BL (link=True) or B.W (link=False) instruction."""
    # ARM Thumb PC is instruction address + 4; target bit 0 (Thumb bit) cleared
    offset = (target_va & ~1) - (pc_va + 4)
    if offset % 2 != 0 or not (-(1 << 24) <= offset < (1 << 24)):
        raise ValueError(f"Branch out of range: 0x{pc_va:08x} -> 0x{target_va:08x} (off={offset})")
    imm24 = (offset >> 1) & 0xFFFFFF
    s = (imm24 >> 23) & 1
    i1 = (imm24 >> 22) & 1
    i2 = (imm24 >> 21) & 1
    imm10 = (imm24 >> 11) & 0x3FF
    imm11 = imm24 & 0x7FF
    j1 = (~(i1 ^ s)) & 1
    j2 = (~(i2 ^ s)) & 1
    hw1 = 0xF000 | (s << 10) | imm10
    hw2 = (0xD000 if link else 0x9000) | (j1 << 13) | (j2 << 11) | imm11
    return struct.pack("<HH", hw1, hw2)


def encode_thumb2_movw_movt(insn_bytes: bytes, val16: int) -> bytes:
    """Patch 16-bit immediate into an existing Thumb-2 MOVW or MOVT instruction."""
    hw1, hw2 = struct.unpack("<HH", insn_bytes)
    imm4 = (val16 >> 12) & 0xF
    i = (val16 >> 11) & 1
    imm3 = (val16 >> 8) & 0x7
    imm8 = val16 & 0xFF
    hw1 = (hw1 & ~0x040F) | (i << 10) | imm4
    hw2 = (hw2 & ~0x70FF) | (imm3 << 12) | imm8
    return struct.pack("<HH", hw1, hw2)


# ---------------------------------------------------------------------------
# Minimal Deterministic 32-bit ARM ELF Object Linker (Zero External ld Needed)
# ---------------------------------------------------------------------------

def link_arm_obj_to_cave(obj_path: str, base_va: int, max_size: int) -> tuple[bytes, dict[str, int]]:
    """Link a freestanding Cortex-M33 .o file into a contiguous flat binary at `base_va`."""
    elf = open(obj_path, "rb").read()
    e_shoff, _, _, _, _, e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<IIHHHHHH", elf, 32)

    sections = []
    for i in range(e_shnum):
        sh = struct.unpack_from("<10I", elf, e_shoff + i * e_shentsize)
        sections.append({
            "idx": i,
            "sh_name": sh[0], "sh_type": sh[1], "sh_flags": sh[2], "sh_addr": sh[3],
            "sh_offset": sh[4], "sh_size": sh[5], "sh_link": sh[6], "sh_info": sh[7],
            "sh_addralign": sh[8], "sh_entsize": sh[9],
        })

    shstr_sec = sections[e_shstrndx]
    shstr = elf[shstr_sec["sh_offset"] : shstr_sec["sh_offset"] + shstr_sec["sh_size"]]
    for s in sections:
        end = shstr.index(b"\x00", s["sh_name"])
        s["name"] = shstr[s["sh_name"] : end].decode("ascii", errors="replace")

    # Collect allocatable code/rodata sections (ignore .ARM.exidx, comments, notes)
    alloc_secs = [
        s for s in sections
        if (s["sh_flags"] & 0x2)  # SHF_ALLOC
        and s["sh_size"] > 0
        and not s["name"].startswith(".ARM.exidx")
        and not s["name"].startswith(".ARM.extab")
    ]

    # Layout sequentially with alignment
    out = bytearray()
    sec_va: dict[int, int] = {}
    for s in alloc_secs:
        align = max(1, s["sh_addralign"])
        while (len(out) % align) != 0:
            out.append(0)
        sec_va[s["idx"]] = base_va + len(out)
        if s["sh_type"] == 8:  # SHT_NOBITS (.bss)
            raise RuntimeError(f"Unexpected .bss section in freestanding cave code: {s['name']}")
        out.extend(elf[s["sh_offset"] : s["sh_offset"] + s["sh_size"]])

    while len(out) % 4 != 0:
        out.append(0)

    if len(out) > max_size:
        raise RuntimeError(f"Compiled cave payload ({len(out)} B) exceeds limit ({max_size} B)!")

    # Parse symbol table
    symtab = next(s for s in sections if s["sh_type"] == 2)  # SHT_SYMTAB
    strtab = sections[symtab["sh_link"]]
    str_data = elf[strtab["sh_offset"] : strtab["sh_offset"] + strtab["sh_size"]]
    n_syms = symtab["sh_size"] // 16
    syms = []
    sym_map: dict[str, int] = {}
    for i in range(n_syms):
        st_name, st_value, st_size, st_info, st_other, st_shndx = struct.unpack_from(
            "<IIIBBH", elf, symtab["sh_offset"] + i * 16
        )
        end = str_data.index(b"\x00", st_name)
        name = str_data[st_name:end].decode("ascii", errors="replace")
        st_type = st_info & 0xF
        va = None
        if st_shndx in sec_va:
            va = sec_va[st_shndx] + st_value
            # Ensure Thumb bit is set for function symbols
            if st_type == 2:  # STT_FUNC
                va |= 1
            if name and not name.startswith("$"):
                sym_map[name] = va
        syms.append({"name": name, "value": st_value, "type": st_type, "shndx": st_shndx, "va": va})

    # Apply SHT_REL relocations for allocatable sections
    for s in sections:
        if s["sh_type"] != 9:  # SHT_REL
            continue
        target_sec_idx = s["sh_info"]
        if target_sec_idx not in sec_va:
            continue
        target_base = sec_va[target_sec_idx]
        n_rel = s["sh_size"] // 8
        for i in range(n_rel):
            r_offset, r_info = struct.unpack_from("<II", elf, s["sh_offset"] + i * 8)
            r_type = r_info & 0xFF
            r_sym = r_info >> 8
            sym = syms[r_sym]
            if sym["va"] is None:
                raise RuntimeError(f"Unresolved external symbol in cave code: {sym['name']}")
            S = sym["va"]
            P = target_base + r_offset
            buf_off = P - base_va

            if r_type == 2:  # R_ARM_ABS32
                A = struct.unpack_from("<I", out, buf_off)[0]
                struct.pack_into("<I", out, buf_off, (S + A) & 0xFFFFFFFF)
            elif r_type in (10, 30):  # R_ARM_THM_CALL (BL) / R_ARM_THM_JUMP24 (B.W)
                out[buf_off : buf_off + 4] = encode_thumb2_branch(P, S, link=(r_type == 10))
            elif r_type == 47:  # R_ARM_THM_MOVW_ABS_NC
                out[buf_off : buf_off + 4] = encode_thumb2_movw_movt(bytes(out[buf_off : buf_off + 4]), S & 0xFFFF)
            elif r_type == 48:  # R_ARM_THM_MOVT_ABS
                out[buf_off : buf_off + 4] = encode_thumb2_movw_movt(bytes(out[buf_off : buf_off + 4]), (S >> 16) & 0xFFFF)
            elif r_type == 40:  # R_ARM_V4BX (marker, no-op)
                pass
            else:
                raise RuntimeError(f"Unsupported ARM relocation type {r_type} for symbol {sym['name']}")

    return bytes(out), sym_map


# ---------------------------------------------------------------------------
# Main Build & Patch Flow
# ---------------------------------------------------------------------------

def patch_checked(img: bytearray, vaddr: int, expected: bytes, replacement: bytes, label: str) -> None:
    off = vaddr - BASE_VMA
    cur = bytes(img[off : off + len(expected)])
    if cur != expected:
        raise RuntimeError(
            f"Patch mismatch at {label} (0x{vaddr:08x}, file 0x{off:x}):\n"
            f"  expected: {expected.hex()}\n"
            f"  actual  : {cur.hex()}"
        )
    if len(replacement) != len(expected):
        raise RuntimeError(f"Patch length mismatch at {label}: {len(replacement)} != {len(expected)}")
    img[off : off + len(replacement)] = replacement
    print(f"  [patch] {label:26s} @ 0x{vaddr:08x} ({len(replacement):2d} B): {expected.hex()} -> {replacement.hex()}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Build custom Keychron G6 HE 8K firmware (Click Intent + PureVector)")
    parser.add_argument("--base", default="keychron-g6-he-8k-v1.0.11+0.bin", help="stock base firmware .bin")
    parser.add_argument("-o", "--output", default="custom-g6he-v1.0.13.bin", help="output patched firmware .bin")
    parser.add_argument("--version", default="1.0.13", help="MCUboot + app version string MAJOR.MINOR.PATCH (default: 1.0.13)")
    parser.add_argument("--pv-profile", default=None, help="optional purevector_*_profile.json to bake in & enable PureVector by default")
    parser.add_argument("--pv-include-rotation", action="store_true", help="also bake the estimated sensor rotation angle from --pv-profile")
    parser.add_argument("--no-fast-scan-boost", action="store_true", help="keep stock 512 us fast scan instead of 256 us (3.9 kHz)")
    parser.add_argument("--ci-disable", action="store_true", help="bake Click Intent disabled by default (can still enable live via g6he_tune.py)")
    parser.add_argument("--export-cave", default=None, help="export compiled open-source cave .bin + .json manifest (zero Keychron bytes) for megastrike-he-studio")
    args = parser.parse_args(argv)

    script_dir = os.path.dirname(os.path.abspath(__file__))
    c_src = os.path.join(script_dir, "fw_patch", "custom_fw.c")
    if not os.path.isfile(args.base):
        print(f"ERROR: base firmware not found: {args.base}", file=sys.stderr)
        return 1
    if not os.path.isfile(c_src):
        print(f"ERROR: C source not found: {c_src}", file=sys.stderr)
        return 1

    # 1. Compile C payload to freestanding Cortex-M33 Thumb-2 object
    with tempfile.TemporaryDirectory() as td:
        obj_path = os.path.join(td, "custom_fw.o")
        cmd = [
            "clang",
            "--target=thumbv8m.main-none-eabi",
            "-mcpu=cortex-m33",
            "-mfloat-abi=soft",
            "-Oz",
            "-ffreestanding",
            "-fno-builtin",
            "-fno-stack-protector",
            "-fno-exceptions",
            "-fomit-frame-pointer",
            "-fno-unwind-tables",
            "-fno-asynchronous-unwind-tables",
            "-Wall",
            "-Wextra",
            "-c", c_src,
            "-o", obj_path,
        ]
        print("Compiling fw_patch/custom_fw.c for Cortex-M33 (Thumb-2, soft-float, -Oz)...")
        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            print(res.stderr, file=sys.stderr)
            return 1
        if res.stderr.strip():
            print(res.stderr.strip())

        cave_blob, syms = link_arm_obj_to_cave(obj_path, CAVE_VMA, CAVE_SIZE)

    print(f"Linked cave payload: {len(cave_blob)} / {CAVE_SIZE} bytes ({CAVE_SIZE - len(cave_blob)} B free)")
    for name in ("hook_hall_sample_trampoline", "hook_hall_press", "hook_paw_read_burst", "cmd6b_trampoline", "g_defaults"):
        if name not in syms:
            raise RuntimeError(f"Required symbol missing: {name}")
        print(f"  sym {name:28s} = 0x{syms[name]:08x}")

    if args.export_cave:
        os.makedirs(os.path.dirname(os.path.abspath(args.export_cave)), exist_ok=True)
        with open(args.export_cave, "wb") as f:
            f.write(cave_blob)
        manifest_path = os.path.splitext(args.export_cave)[0] + ".json"
        with open(manifest_path, "w") as f:
            json.dump({
                "base_vma": BASE_VMA,
                "cave_vma": CAVE_VMA,
                "cave_size": len(cave_blob),
                "symbols": {k: syms[k] for k in ("hook_hall_sample_trampoline", "hook_hall_press", "hook_paw_read_burst", "cmd6b_trampoline", "g_defaults")},
            }, f, indent=2)
        print(f"Exported open-source cave assets: {args.export_cave} & {manifest_path}")
        if args.output == "custom-g6he-v1.0.13.bin" and not os.path.isfile(args.base):
            return 0

    # 2. Optionally override baked-in defaults inside cave_blob (g_defaults struct)
    cave_mut = bytearray(cave_blob)
    def_off = (syms["g_defaults"] & ~1) - CAVE_VMA
    magic = struct.unpack_from("<I", cave_mut, def_off)[0]
    if magic != 0x43464731:
        raise RuntimeError(f"Bad g_defaults magic: 0x{magic:08x}")

    # Layout: cfg_magic (4B) | ci_config_t (24B) | pv_config_t (40B)
    ci_off = def_off + 4
    pv_off = ci_off + 24

    if args.ci_disable:
        cave_mut[ci_off] = 0
        print("  [cfg] Click Intent baked default: DISABLED (enable live via g6he_tune.py)")
    else:
        print("  [cfg] Click Intent baked default: ENABLED (v_min=2000 mV/s, window=8ms, optical fallback ON)")

    if args.pv_profile:
        prof = json.load(open(args.pv_profile))
        q15 = [int(x) for x in prof["firmware_q15"]]
        assert len(q15) == 16
        rot_deg = float(prof.get("sensor_rotation_deg", 0.0)) if args.pv_include_rotation else 0.0
        rot_rad = math.radians(rot_deg)
        cos_q14 = int(round(math.cos(rot_rad) * 16384.0))
        sin_q14 = int(round(math.sin(rot_rad) * 16384.0))
        # pv_config_t: u8 enabled, u8 ema_shift, u16 idle_reset_us, i16 cos_q14, i16 sin_q14, u16 gain_q15[16]
        struct.pack_into("<BBHhh16H", cave_mut, pv_off, 1, 4, 15000, cos_q14, sin_q14, *q15)
        print(f"  [cfg] PureVector baked default  : ENABLED from {args.pv_profile} (rot={rot_deg:+.2f} deg)")
    else:
        print("  [cfg] PureVector baked default  : STANDBY (push profile live via g6he_tune.py or pass --pv-profile)")

    # 3. Load stock firmware & verify clean header padding
    img = bytearray(open(args.base, "rb").read())
    cave_file_off = CAVE_VMA - BASE_VMA  # 0x20
    if any(b != 0 for b in img[cave_file_off : cave_file_off + CAVE_SIZE]):
        raise RuntimeError("Base firmware MCUboot header padding 0x20..0x800 is not all-zero!")
    img[cave_file_off : cave_file_off + len(cave_mut)] = cave_mut

    # 4. Apply all verified hook patches
    print("Applying verified firmware hooks:")
    # Hook 1: Hall sample tap (bl hook_hall_sample_trampoline + 6 NOPs = 16 bytes)
    bl_sample = encode_thumb2_branch(HOOK_HALL_SAMPLE_VA, syms["hook_hall_sample_trampoline"], link=True)
    patch_checked(img, HOOK_HALL_SAMPLE_VA, HOOK_HALL_SAMPLE_ORIG, bl_sample + b"\x00\xbf" * 6, "Hall sample tap")

    # Hook 2: Hall press gate (b.w hook_hall_press = 4 bytes)
    bw_press = encode_thumb2_branch(HOOK_HALL_PRESS_VA, syms["hook_hall_press"], link=False)
    patch_checked(img, HOOK_HALL_PRESS_VA, HOOK_HALL_PRESS_ORIG, bw_press, "Hall press Click Intent")

    # Hook 3 (opt): Fast-scan boost 512 us -> 256 us (3.9 kHz)
    if not args.no_fast_scan_boost:
        patch_checked(img, HOOK_FAST_SCAN_VA, HOOK_FAST_SCAN_ORIG, HOOK_FAST_SCAN_256US, "Fast scan 512us->256us")

    # Hook 3b: Keep MagOptic optical switch strobe active in Magnetic mode for optical fallback
    patch_checked(img, HOOK_OPTICAL_ENABLE_VA, HOOK_OPTICAL_ENABLE_ORIG, HOOK_OPTICAL_ENABLE_ON, "Optical switch fallback strobe")

    # Hook 4: Optical sensor PAW3950 vtable -> PureVector wrapper
    patch_checked(img, HOOK_PAW_VTABLE_VA, HOOK_PAW_VTABLE_ORIG, struct.pack("<I", syms["hook_paw_read_burst"]), "PAW3950 PureVector vtable")

    # Hook 5: Vendor HID cmd 0x6B jump table -> Live tuner
    patch_checked(img, HOOK_CMD6B_JTAB_VA, HOOK_CMD6B_JTAB_ORIG, struct.pack("<I", syms["cmd6b_trampoline"]), "Vendor HID cmd 0x6B")

    # Hook 6: Carve 1 KiB RW RAM from top of Zephyr system heap
    patch_checked(img, HOOK_HEAP_END_VA, HOOK_HEAP_END_ORIG, HOOK_HEAP_END_NEW, "Carve 1 KiB RW SRAM")

    # 5. Bump MCUboot header version & app info string so MCUboot selects the new slot
    parts = [int(x) for x in args.version.split(".")]
    if len(parts) != 3:
        raise ValueError("--version must be MAJOR.MINOR.PATCH (e.g. 1.0.13)")
    maj, minor, rev = parts
    # MCUboot header version at offset 0x14: u8 major, u8 minor, u16 revision, u32 build_num
    struct.pack_into("<BBHI", img, 0x14, maj, minor, rev, 0)
    ver_str = f"{maj}.{minor}.{rev}+0".encode("ascii")
    if len(ver_str) != 8:
        raise ValueError(f"Version string '{ver_str.decode()}' must be 8 chars (e.g. 1.0.13+0)")
    orig_ver = bytes(img[VER_STR_FILE_OFF : VER_STR_FILE_OFF + 8])
    if orig_ver != b"1.0.11+0":
        raise RuntimeError(f"Unexpected app version string at 0x{VER_STR_FILE_OFF:x}: {orig_ver!r}")
    img[VER_STR_FILE_OFF : VER_STR_FILE_OFF + 8] = ver_str
    print(f"  [ver]   MCUboot & app version bumped: 1.0.11+0 -> {ver_str.decode()}")

    with open(args.output, "wb") as f:
        f.write(img)

    print(f"\nSUCCESS: Wrote {args.output} ({len(img)} bytes).")
    print(f"Flash via: python3 flash_g6he.py flash {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
