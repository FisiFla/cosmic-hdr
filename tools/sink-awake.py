#!/usr/bin/env python3
"""Is the display on an HDMI connector switched on?

  sudo sink-awake.py [connector]      connector defaults to HDMI-A-1

A TV in standby still answers with its EDID, so the kernel says "connected",
but its HDMI receiver is off: link training fails and nothing sent is shown.
What tells the two apart is the sink's status registers (SCDC, I2C address
0x54 on the connector's DDC bus), which only answer while the receiver has
power. This reads them and changes nothing.

Exit status: 0 awake, 1 asleep (EDID answers, SCDC does not), 2 cannot tell
(no I2C bus found for the connector, not HDMI 2.x, not root).
Standard library only; needs the i2c-dev module.
"""
import ctypes
import fcntl
import glob
import os
import re
import sys

I2C_RDWR, I2C_M_RD = 0x0707, 1


class Msg(ctypes.Structure):
    _fields_ = [
        ("addr", ctypes.c_uint16),
        ("flags", ctypes.c_uint16),
        ("len", ctypes.c_uint16),
        ("buf", ctypes.POINTER(ctypes.c_uint8)),
    ]


class Rdwr(ctypes.Structure):
    _fields_ = [("msgs", ctypes.POINTER(Msg)), ("nmsgs", ctypes.c_uint32)]


def read(fd, addr, reg, count):
    out = (ctypes.c_uint8 * 1)(reg)
    buf = (ctypes.c_uint8 * count)()
    msgs = (Msg * 2)(Msg(addr, 0, 1, out), Msg(addr, I2C_M_RD, count, buf))
    fcntl.ioctl(fd, I2C_RDWR, Rdwr(msgs, 2))
    return bytes(buf)


def has_scdc(edid):
    """The EDID's HDMI Forum data block says the sink has status registers."""
    for start in range(128, len(edid) - 127, 128):
        block = edid[start:start + 128]
        if block[0] != 0x02:  # not a CTA extension
            continue
        at, end = 4, block[2] if 4 <= block[2] <= 127 else 4
        while at < end:
            tag, size = block[at] >> 5, block[at] & 0x1F
            data = block[at + 1:at + 1 + size]
            at += 1 + size
            # vendor block of the HDMI Forum, or the same content as an
            # extended block (HF-SCDB, extended tag 0x79, two reserved bytes)
            if tag == 3 and data[:3] == b"\xd8\x5d\xc4":
                body = data[3:]
            elif tag == 7 and data[:1] == b"\x79":
                body = data[3:]
            else:
                continue
            if len(body) >= 3 and body[2] & 0x80:
                return True
    return False


def main():
    connector = sys.argv[1] if len(sys.argv) > 1 else "HDMI-A-1"
    if not re.fullmatch(r"[A-Za-z0-9-]+", connector):
        return 2
    card = re.fullmatch(r"card[0-9]+-(.+)", connector)
    pattern = connector if card else f"card*-{connector}"
    paths = glob.glob(f"/sys/class/drm/{pattern}/edid")
    if len(paths) > 1:
        print(f"{connector}: several ports, specify the card")
        return 2
    edid = b""
    if paths:
        with open(paths[0], "rb") as source:
            edid = source.read()
    # the first 12 bytes: header, maker and product; enough to find the bus
    want = edid[:12]
    if len(want) < 12:
        print(f"{connector}: no EDID, cannot tell")
        return 2
    if not (card[1] if card else connector).startswith("HDMI") or not has_scdc(edid):
        print(f"{connector}: no status registers on this kind of display, cannot tell")
        return 2
    # Identical panels on different cards can have identical EDIDs.
    # For qualified ports use only the DDC adapter linked by the kernel.
    if card:
        adapter = os.path.basename(os.path.realpath(os.path.join(os.path.dirname(paths[0]), "ddc")))
        buses = [f"/dev/{adapter}"] if re.fullmatch(r"i2c-[0-9]+", adapter) else []
    else:
        buses = sorted(glob.glob("/dev/i2c-*"))
    for bus in buses:
        try:
            fd = os.open(bus, os.O_RDWR)
        except OSError:
            continue
        try:
            if read(fd, 0x50, 0, 12) != want:
                continue
            try:
                status = read(fd, 0x54, 0x40, 1)[0]
                rate = read(fd, 0x54, 0x31, 1)[0] & 0x0F
            except OSError:
                print(f"{connector}: asleep (EDID answers on {bus}, the sink's status registers do not)")
                return 1
            link = f"FRL rate {rate}" if rate else ("TMDS clock seen" if status & 1 else "no signal locked")
            print(f"{connector}: awake ({link})")
            return 0
        except OSError:
            continue
        finally:
            os.close(fd)
    print(f"{connector}: no I2C bus with this display's EDID, cannot tell")
    return 2


if __name__ == "__main__":
    sys.exit(main())
