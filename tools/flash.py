#!/usr/bin/env python3
"""Flash firmware.uf2 to the fork.

If the fork is running (CDC VID 1209:0001), sends `dfu` to reboot into the
RP2040 bootloader; otherwise expects the board already in BOOTSEL (RPI-RP2).
Then copies firmware.uf2 to the RPI-RP2 drive and waits for CDC to return.
"""
import ctypes
import shutil
import string
import sys
import time
from pathlib import Path

from serial.tools import list_ports

VID, PID = 0x1209, 0x0001


def pico_port():
    for p in list_ports.comports():
        if p.vid == VID and p.pid == PID:
            return p.device
    return None


def find_rpi_drive():
    k32 = ctypes.windll.kernel32
    for ch in string.ascii_uppercase:
        root = f"{ch}:\\"
        if k32.GetDriveTypeW(root) != 2:  # DRIVE_REMOVABLE
            continue
        buf = ctypes.create_unicode_buffer(64)
        if k32.GetVolumeInformationW(root, buf, 64, None, None, None, None, 0):
            if buf.value.upper() == "RPI-RP2":
                return ch
    return None


def main():
    uf2 = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent / "firmware.uf2")
    if not uf2.is_file():
        sys.exit(f"UF2 not found: {uf2}")

    drive = find_rpi_drive()
    if drive is None:
        port = pico_port()
        if port is None:
            sys.exit("Neither RPI-RP2 nor a running fork (VID 1209:0001) found")
        import serial
        print(f"sending dfu on {port}")
        with serial.Serial(port, 115200, timeout=0.2) as s:
            time.sleep(0.2)
            s.write(b"dfu\n")
            time.sleep(0.4)
        deadline = time.time() + 25
        while time.time() < deadline and drive is None:
            drive = find_rpi_drive()
            time.sleep(0.3)
        if drive is None:
            sys.exit("RPI-RP2 did not appear after dfu")

    print(f"copying {uf2.name} -> {drive}:\\{uf2.name}")
    shutil.copyfile(uf2, f"{drive}:\\{uf2.name}")

    deadline = time.time() + 25
    port = None
    while time.time() < deadline and port is None:
        port = pico_port()
        time.sleep(0.3)
    if port is None:
        sys.exit("device did not re-enumerate after flashing")
    print(f"firmware back on {port}")
    time.sleep(1.5)


if __name__ == "__main__":
    main()
