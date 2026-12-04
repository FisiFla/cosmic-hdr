#!/usr/bin/env python3
"""A mouse that exists for the length of this script, for tests on a spare VT.

  sudo uinput-mouse.py STEP...

  DX,DY      move by that much, a few units at a time
  wiggle=S   one unit right and back, for S seconds (keeps the cursor shown)
  sleep=S    do nothing for S seconds

The kernel hands the device to whichever session is in the foreground, so run
it only while the test compositor has the screen. Pointer acceleration applies:
distances are approximate. Standard library only.
"""
import fcntl
import os
import struct
import sys
import time

UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_RELBIT = 0x40045564, 0x40045565, 0x40045566
UI_DEV_SETUP, UI_DEV_CREATE, UI_DEV_DESTROY = 0x405C5503, 0x5501, 0x5502
EV_SYN, EV_KEY, EV_REL = 0, 1, 2
REL_X, REL_Y, BTN_LEFT = 0, 1, 0x110


def emit(fd, kind, code, value):
    os.write(fd, struct.pack("llHHi", 0, 0, kind, code, value))


def move(fd, dx, dy):
    if dx:
        emit(fd, EV_REL, REL_X, dx)
    if dy:
        emit(fd, EV_REL, REL_Y, dy)
    emit(fd, EV_SYN, 0, 0)


def glide(fd, dx, dy, unit=8):
    """dx, dy in events of at most `unit`, 2 ms apart."""
    count = max(abs(dx), abs(dy), 1) // unit + 1
    done_x = done_y = 0
    for i in range(1, count + 1):
        x, y = dx * i // count, dy * i // count
        move(fd, x - done_x, y - done_y)
        done_x, done_y = x, y
        time.sleep(0.002)


def main():
    steps = sys.argv[1:]
    if not steps:
        sys.exit(__doc__)
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_KEY)
    fcntl.ioctl(fd, UI_SET_KEYBIT, BTN_LEFT)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_REL)
    fcntl.ioctl(fd, UI_SET_RELBIT, REL_X)
    fcntl.ioctl(fd, UI_SET_RELBIT, REL_Y)
    # struct uinput_setup: bus (BUS_VIRTUAL), vendor, product, version, name, ff_effects_max
    fcntl.ioctl(fd, UI_DEV_SETUP, struct.pack("HHHH80sI", 6, 0x1234, 0x5678, 1, b"cosmic-hdr test mouse", 0))
    fcntl.ioctl(fd, UI_DEV_CREATE)
    try:
        time.sleep(1.5)  # until the compositor has taken the new device
        for step in steps:
            if step.startswith("wiggle="):
                end = time.monotonic() + float(step[7:])
                while time.monotonic() < end:
                    move(fd, 1, 0)
                    time.sleep(0.05)
                    move(fd, -1, 0)
                    time.sleep(0.05)
            elif step.startswith("sleep="):
                time.sleep(float(step[6:]))
            else:
                dx, dy = (int(n) for n in step.split(","))
                glide(fd, dx, dy)
        time.sleep(0.2)
    finally:
        fcntl.ioctl(fd, UI_DEV_DESTROY)
        os.close(fd)


if __name__ == "__main__":
    main()
