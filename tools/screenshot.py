#!/usr/bin/env python3
"""Fetch what the display shows over USB and save it as PNG.

After the command "s" the firmware sends a header line
"SCREENSHOT <width> <height>", the pixels as RGB565 (big-endian), and
"SCREENSHOT END".

    python3 tools/screenshot.py screen.png
    python3 tools/screenshot.py overview.png air.png weather.png   # all screens

With several files the display moves to the next screen (command "n")
after each one. If opening the port restarts the board, the script waits
for the dashboard to come up. Needs pyserial (pip install pyserial).
"""

import argparse
import glob
import struct
import sys
import time
import zlib

import serial


def write_png(path, width, height, rgb):
    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    raw = b"".join(b"\x00" + rgb[y * width * 3:(y + 1) * width * 3] for y in range(height))
    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def rgb565_to_rgb888(data):
    out = bytearray()
    for i in range(0, len(data), 2):
        v = (data[i] << 8) | data[i + 1]
        r, g, b = (v >> 11) & 0x1F, (v >> 5) & 0x3F, v & 0x1F
        out += bytes(((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)))
    return bytes(out)


def wait_for(ser, needle, timeout):
    """Reads lines until `needle` shows up; returns the line from there."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        line = ser.readline().decode("utf-8", "replace").strip()
        if needle in line:
            return line[line.index(needle):]
    return None


def grab(ser, path):
    ser.reset_input_buffer()
    ser.write(b"s")
    # The header may follow a log line that was being written.
    line = wait_for(ser, "SCREENSHOT ", 30)
    if not line or line.endswith("END"):
        sys.exit("no answer from the display")
    _, w, h = line.split()[:3]
    width, height = int(w), int(h)
    size = width * height * 2
    ser.timeout = 30  # 153,600 bytes at 115,200 baud take about 13 s
    data = ser.read(size)
    ser.timeout = 1
    if len(data) != size:
        sys.exit(f"incomplete: {len(data)} of {size} bytes")
    write_png(path, width, height, rgb565_to_rgb888(data))
    print(f"{path}: {width}x{height}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("output", nargs="+", help="one PNG file per screen, starting with the current one")
    ap.add_argument("--port", help="default: the first /dev/ttyUSB* or /dev/ttyACM*")
    ap.add_argument("--wait", type=int, default=0, help="seconds to wait before the first picture")
    args = ap.parse_args()

    port = args.port or (sorted(glob.glob("/dev/ttyUSB*") + glob.glob("/dev/ttyACM*")) or [None])[0]
    if not port:
        sys.exit("no serial port found; pass --port")
    ser = serial.Serial()
    ser.port = port
    ser.baudrate = 115200
    ser.timeout = 1
    ser.dtr = False
    ser.rts = False
    ser.open()

    # On Linux, opening the port often restarts the board.
    first = wait_for(ser, "", 2) or ""
    if "rst:" in first or wait_for(ser, "cyd-air-dashboard", 2) is not None:
        print("board restarted, waiting for the dashboard ...")
        if wait_for(ser, "Dashboard ready", 60) is None:
            sys.exit("the dashboard did not come up")
        time.sleep(2)
    if args.wait:
        time.sleep(args.wait)

    for i, path in enumerate(args.output):
        if i > 0:
            ser.write(b"n")
            time.sleep(1.5)  # let the new screen draw
        grab(ser, path)
    ser.close()


if __name__ == "__main__":
    main()
