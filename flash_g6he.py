#!/usr/bin/env python3
"""Keychron G6 HE 8K USB HID OTA flasher.

Works in both normal mouse mode (3434:d09d) and recovery bootloader mode
(3434:d002). The firmware file is treated as an opaque byte stream: only its
length and Keychron CRC-32 are used, and no firmware contents or metadata are
parsed or printed.

Usage:
    python3 flash_g6he.py info
    python3 flash_g6he.py flash firmware.bin
    python3 flash_g6he.py flash firmware.bin --enter-bootloader
    python3 flash_g6he.py enter-bootloader

See README.md for details, including the stock bootloader's Ed25519 signature
requirement.
"""

from __future__ import annotations

import argparse
import glob
import os
import select
import struct
import sys
import time
import zlib

# USB IDs exposed by the G6 HE 8K
APP_USB_ID = "00003434:0000D09D"
BOOTLOADER_USB_ID = "00003434:0000D002"

OTA_REPORT_ID_OUT = 0xB2
OTA_REPORT_ID_IN = 0xB1
OTA_REPORT_DATA_SIZE = 32
MAX_CHUNK_SIZE = OTA_REPORT_DATA_SIZE - 8  # magic2 + len + ~len + seq + cmd + crc2


def _hidraw_candidates() -> list[tuple[str, str]]:
    """Return [(device_path, mode)] for G6 HE OTA HID interfaces."""
    found: list[tuple[str, str]] = []
    for sysfs in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        uevent_p = os.path.join(sysfs, "device", "uevent")
        rdesc_p = os.path.join(sysfs, "device", "report_descriptor")
        if not (os.path.exists(uevent_p) and os.path.exists(rdesc_p)):
            continue
        uevent = open(uevent_p, "r", errors="replace").read().upper()
        if APP_USB_ID in uevent:
            mode = "app"
        elif BOOTLOADER_USB_ID in uevent:
            mode = "bootloader"
        else:
            continue
        try:
            rdesc = open(rdesc_p, "rb").read()
        except OSError:
            continue
        # OTA HID interface: report IDs 0xB1 (IN) and 0xB2 (OUT)
        if b"\x85\xb1" not in rdesc or b"\x85\xb2" not in rdesc:
            continue
        found.append(("/dev/" + os.path.basename(sysfs), mode))
    return found


def find_ota_hidraw(prefer_bootloader: bool = False) -> tuple[str, str] | None:
    cands = _hidraw_candidates()
    if not cands:
        return None
    if prefer_bootloader:
        for c in cands:
            if c[1] == "bootloader":
                return c
    # Prefer normal mode if somehow both are present
    for c in cands:
        if c[1] == "app":
            return c
    return cands[0]


def make_packet(cmd: int, args: bytes = b"", seq: int = 1, magic: bytes = b"\xaa\x55") -> bytes:
    """Build one 0xB2 HID OTA request report (report ID + 32 data bytes)."""
    if len(magic) != 2:
        raise ValueError("magic must be 2 bytes")
    length = len(args) + 3  # cmd + args + checksum? see protocol: L = len(args) + 3
    body = bytes([cmd]) + args
    csum = sum(body) & 0xFFFF
    pkt = magic + bytes([length, (~length) & 0xFF, seq & 0xFF]) + body + struct.pack("<H", csum)
    if len(pkt) > OTA_REPORT_DATA_SIZE:
        raise ValueError(f"packet too large: {len(pkt)} > {OTA_REPORT_DATA_SIZE}")
    return bytes([OTA_REPORT_ID_OUT]) + pkt + b"\x00" * (OTA_REPORT_DATA_SIZE - len(pkt))


def parse_response(raw: bytes) -> dict | None:
    if len(raw) < 7 or raw[0:2] != b"\xaa\x55":
        return None
    length = raw[2]
    if ((~length) & 0xFF) != raw[3]:
        return None
    # raw[4] = device sequence, raw[5:3+length] = response body
    if len(raw) < 5 + length:
        return None
    body = raw[5 : 3 + length]
    return {
        "dev_seq": raw[4],
        "L": length,
        "body": body,
        "checksum_ok": (raw[length + 3] | (raw[length + 4] << 8)) == (sum(body) & 0xFFFF),
    }


def _drain(fd: int) -> None:
    while True:
        r, _, _ = select.select([fd], [], [], 0)
        if not r:
            break
        try:
            chunk = os.read(fd, 256)
        except (BlockingIOError, InterruptedError):
            break
        except OSError:
            break
        if not chunk:
            break


def xfer(
    fd: int,
    cmd: int,
    args: bytes = b"",
    seq: int = 1,
    magic: bytes = b"\xaa\x55",
    timeout: float = 1.0,
    allow_disconnect: bool = False,
) -> tuple[bytes, dict | None]:
    """Send one OTA command and return (raw_response_bytes_after_report_id, parsed)."""
    _drain(fd)
    packet = make_packet(cmd, args, seq=seq, magic=magic)
    try:
        os.write(fd, packet)
    except OSError:
        if allow_disconnect:
            return b"", None
        raise

    buf = b""
    deadline = time.monotonic() + timeout
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        r, _, _ = select.select([fd], [], [], remaining)
        if not r:
            break
        try:
            chunk = os.read(fd, 128)
        except (BlockingIOError, InterruptedError):
            continue
        except OSError:
            if allow_disconnect:
                break
            raise
        if not chunk:
            break
        if chunk[0] != OTA_REPORT_ID_IN:
            continue
        buf += chunk[1:]
        if len(buf) >= 3:
            need = buf[2] + 5
            if len(buf) >= need:
                break
    return buf, parse_response(buf)


def _printable_runs(data: bytes, min_len: int = 3) -> list[str]:
    out = []
    run = bytearray()
    for b in data:
        if 32 <= b < 127:
            run.append(b)
        else:
            if len(run) >= min_len:
                out.append(run.decode("ascii"))
            run.clear()
    if len(run) >= min_len:
        out.append(run.decode("ascii"))
    return out


def query_device_info(fd: int) -> dict:
    """Read device info/build/firmware-id strings via 0x60, 0x6F, 0xF2."""
    info: dict = {}
    for cmd, label in ((0x60, "info"), (0x6F, "build"), (0xF2, "fwid")):
        _, resp = xfer(fd, cmd, seq=1 if cmd == 0x60 else (2 if cmd == 0x6F else 3), timeout=1.0)
        if not resp:
            continue
        info[label] = resp["body"]
        runs = _printable_runs(resp["body"])
        if runs:
            info[label + "_text"] = " | ".join(runs)
    return info


def cmd_info(args: argparse.Namespace) -> int:
    dev = find_ota_hidraw()
    if not dev:
        print("ERROR: Keychron G6 HE 8K OTA HID interface not found.", file=sys.stderr)
        print("       Is the mouse connected via a data-capable USB cable?", file=sys.stderr)
        return 1
    path, mode = dev
    print(f"Device: {path} ({mode} mode)")
    fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
    try:
        info = query_device_info(fd)
    finally:
        os.close(fd)
    for key in ("info_text", "build_text", "fwid_text"):
        if key in info:
            print(f"  {key[:-5]:5s}: {info[key]}")
    if not info:
        print("ERROR: no OTA responses received.", file=sys.stderr)
        return 1
    return 0


def wait_for_device(mode: str | None = None, timeout: float = 15.0) -> tuple[str, str] | None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for cand in _hidraw_candidates():
            if mode is None or cand[1] == mode:
                return cand
        time.sleep(0.2)
    return None


def enter_bootloader(timeout: float = 15.0) -> tuple[str, str] | None:
    dev = find_ota_hidraw(prefer_bootloader=True)
    if not dev:
        print("ERROR: mouse OTA interface not found.", file=sys.stderr)
        return None
    if dev[1] == "bootloader":
        print("Already in bootloader mode.")
        return dev
    path, _ = dev
    print("Requesting reboot into bootloader (0xFF)...")
    fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
    try:
        xfer(fd, 0xFF, seq=1, timeout=0.5, allow_disconnect=True)
    except OSError:
        pass
    finally:
        os.close(fd)
    got = wait_for_device("bootloader", timeout)
    if got:
        print(f"Bootloader detected: {got[0]}")
    else:
        print("ERROR: bootloader (3434:d002) did not appear.", file=sys.stderr)
    return got


def _retry_chunk(fd: int, data: bytes, off: int, chunk: bytes, seq_holder: list[int], retries: int = 5) -> None:
    last_err = None
    for attempt in range(retries):
        seq = seq_holder[0]
        _, resp = xfer(fd, 0x64, chunk, seq=seq, timeout=1.0)
        if resp and len(resp["body"]) >= 3:
            body = resp["body"]
            # ACK: 0xA1 ... cmd 0x64. Explicit flash error has status bytes 00 00.
            if body[0] == 0xA1 and body[2] == 0x64:
                seq_holder[0] = (seq % 255) + 1
                return
            if len(body) >= 5 and body[3] == 0 and body[4] == 0:
                last_err = f"device reported flash error at offset {off}: {body.hex()}"
                break
            last_err = f"unexpected 0x64 response at offset {off}: {body.hex()}"
        else:
            last_err = f"timeout waiting for 0x64 response at offset {off}"
        time.sleep(0.01 * (attempt + 1))
    raise RuntimeError(last_err or f"chunk write failed at offset {off}")


def flash_firmware(fw_path: str, do_reboot: bool = True, chunk_size: int = MAX_CHUNK_SIZE) -> int:
    if not os.path.isfile(fw_path):
        print(f"ERROR: firmware file not found: {fw_path}", file=sys.stderr)
        return 1
    if not (1 <= chunk_size <= MAX_CHUNK_SIZE):
        print(f"ERROR: chunk size must be 1..{MAX_CHUNK_SIZE}", file=sys.stderr)
        return 1

    # Treat the image as opaque bytes; only length and CRC are used.
    with open(fw_path, "rb") as f:
        data = f.read()
    if not data:
        print("ERROR: firmware file is empty.", file=sys.stderr)
        return 1
    crc = (zlib.crc32(data) ^ 0xFFFFFFFF) & 0xFFFFFFFF

    dev = find_ota_hidraw()
    if not dev:
        print("ERROR: Keychron G6 HE 8K OTA HID interface not found.", file=sys.stderr)
        return 1
    path, mode = dev
    print(f"Firmware: {fw_path} ({len(data)} bytes, crc32={crc:#010x})")
    print(f"Target:   {path} ({mode} mode)")

    fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
    try:
        info = query_device_info(fd)
        if info.get("info_text"):
            print(f"Before:   {info['info_text']}")

        # Mode 0 = CRC calculation enabled (0x65 verifies the running CRC)
        _, r62 = xfer(fd, 0x62, b"\x00", seq=2, timeout=1.0)
        if not r62 or len(r62["body"]) < 4 or r62["body"][3] != 0:
            raise RuntimeError(f"0x62 (set mode) failed: {r62}")

        # Start OTA: requires magic 0xAA56
        _, r63 = xfer(fd, 0x63, b"", seq=3, magic=b"\xaa\x56", timeout=3.0)
        if not r63 or len(r63["body"]) < 3 or r63["body"][0] != 0xA1 or r63["body"][2] != 0x63:
            raise RuntimeError(f"0x63 (start OTA) failed: {r63}")

        # Stream data in 0x64 chunks
        total = len(data)
        seq_holder = [1]
        t0 = time.monotonic()
        sent = 0
        n_pkts = 0
        for off in range(0, total, chunk_size):
            chunk = data[off : off + chunk_size]
            _retry_chunk(fd, data, off, chunk, seq_holder)
            sent += len(chunk)
            n_pkts += 1
            # Give the async RRAM writer a little headroom, as in the proven flasher.
            if sent % 512 < chunk_size:
                time.sleep(0.002)
            if n_pkts % 2000 == 0:
                dt = time.monotonic() - t0
                pct = sent * 100.0 / total
                print(f"  {sent}/{total} bytes ({pct:.1f}%) in {dt:.1f}s", flush=True)
        time.sleep(0.05)
        print(f"Streamed {total} bytes in {n_pkts} packets ({time.monotonic() - t0:.2f}s)")

        # Finish + verify CRC
        args65 = struct.pack("<II", crc, crc)
        _, r65 = xfer(fd, 0x65, args65, seq=seq_holder[0], timeout=8.0)
        if not r65 or len(r65["body"]) < 5 or r65["body"][4] != 0:
            raise RuntimeError(f"0x65 (verify) failed: {r65}")
        print("Verify:   OK (CRC accepted by device)")

        if not do_reboot:
            print("Reboot skipped (--no-reboot).")
            return 0

        # Reboot. The device may drop off USB before sending a response.
        print("Rebooting...")
        try:
            xfer(fd, 0x66, b"", seq=(seq_holder[0] % 255) + 1, timeout=1.0, allow_disconnect=True)
        except OSError:
            pass
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    finally:
        try:
            os.close(fd)
        except OSError:
            pass

    print("Waiting for device to re-enumerate...")
    deadline = time.monotonic() + 15.0
    newdev = None
    while time.monotonic() < deadline:
        newdev = find_ota_hidraw()
        if newdev and newdev[0] != path:
            break
        time.sleep(0.25)
    if not newdev:
        print("WARNING: device did not re-enumerate within 15 s. Check the USB cable; do not unplug during a flash.", file=sys.stderr)
        return 1
    path2, mode2 = newdev
    print(f"Re-enumerated: {path2} ({mode2} mode)")
    if mode2 == "bootloader":
        print("NOTE: device is in recovery bootloader mode (3434:d002).")
        print("      This happens if the uploaded image was rejected by MCUboot (e.g. unsigned/bad signature).")
        print(f"      To restore stock firmware: python3 {os.path.basename(__file__)} flash keychron-g6-he-8k-v1.0.11+0.bin")
        return 2
    fd2 = os.open(path2, os.O_RDWR | os.O_NONBLOCK)
    try:
        info2 = query_device_info(fd2)
        if info2.get("info_text"):
            print(f"After:    {info2['info_text']}")
        if info2.get("fwid_text"):
            print(f"FWID:     {info2['fwid_text']}")
    finally:
        os.close(fd2)
    return 0


def cmd_flash(args: argparse.Namespace) -> int:
    if args.enter_bootloader:
        if not enter_bootloader():
            return 1
    return flash_firmware(args.firmware, do_reboot=not args.no_reboot, chunk_size=args.chunk_size)


def cmd_enter_bootloader(args: argparse.Namespace) -> int:
    return 0 if enter_bootloader() else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Keychron G6 HE 8K USB HID OTA flasher")
    sub = parser.add_subparsers(dest="command", required=True)

    p_info = sub.add_parser("info", help="show device firmware/build IDs")
    p_info.set_defaults(func=cmd_info)

    p_flash = sub.add_parser("flash", help="upload a firmware image over USB HID OTA")
    p_flash.add_argument("firmware", help="path to firmware .bin (treated as opaque bytes)")
    p_flash.add_argument("--no-reboot", action="store_true", help="do not send the 0x66 reboot command")
    p_flash.add_argument("--chunk-size", type=int, default=MAX_CHUNK_SIZE, help=f"bytes per 0x64 packet (max {MAX_CHUNK_SIZE})")
    p_flash.add_argument("--enter-bootloader", action="store_true", help="reboot into 3434:d002 recovery bootloader first")
    p_flash.set_defaults(func=cmd_flash)

    p_bl = sub.add_parser("enter-bootloader", help="reboot the mouse into 3434:d002 recovery mode")
    p_bl.set_defaults(func=cmd_enter_bootloader)

    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\nInterrupted.", file=sys.stderr)
        sys.exit(130)
