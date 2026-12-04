#!/usr/bin/env python3
"""Grey bars brighter than SDR white, for checking what a capture makes of them.

  capture-bars.py make OUT.yuv
      One 1280x720 frame, yuv420p10le, PQ in limited range. Upper half: ten
      bars, left to right 10 ... 1000 cd/m². Lower half: 50 cd/m² all the way
      across, so that a capture which is mirrored or upside down shows.

  capture-bars.py check CAPTURE.ppm SDR_NITS PEAK_NITS [CONTENT_PEAK [flat]]
      Holds a capture of the frame, shown fullscreen on an HDR output with
      that SDR brightness and peak, against what the compositor should have
      made of it: the surface rolled off to the output's peak, then the whole
      frame rolled off to SDR white for the capture. With `flat` the second
      step is left out: what a capture was before it existed, with everything
      above SDR white at 255.

The formulas are those of cosmic-comp-color (tonemap.rs, pipeline.rs).
"""
import sys

BARS = (10, 50, 100, 203, 300, 400, 500, 600, 800, 1000)
LOWER = 50
WIDTH, HEIGHT = 1280, 720
REFERENCE = 203.0
# 8-bit codes a bar may be off by: the clip is lossy and mpv scales it
CODES = 3

M1, M2 = 2610 / 16384, 2523 / 4096 * 128
C1, C2, C3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32


def pq(nits):
    y = (max(nits, 0.0) / 10000.0) ** M1
    return ((C1 + C2 * y) / (1 + C3 * y)) ** M2


def pq_eotf(signal):
    p = max(signal, 0.0) ** (1 / M2)
    return 10000.0 * (max(p - C1, 0.0) / (C2 - C3 * p)) ** (1 / M1)


def roll_off(nits, src_peak, dst_peak):
    """BT.2390, for grey."""
    if src_peak <= dst_peak or nits <= 1e-6:
        return nits
    sp = pq(src_peak)
    e1 = min(pq(nits) / sp, 1.0)
    max_lum = pq(dst_peak) / sp
    ks = 1.5 * max_lum - 0.5
    if e1 < ks:
        return nits
    t = (e1 - ks) / (1.0 - ks)
    t2, t3 = t * t, t * t * t
    e2 = (2 * t3 - 3 * t2 + 1) * ks + (t3 - 2 * t2 + t) * (1 - ks) + (-2 * t3 + 3 * t2) * max_lum
    return pq_eotf(e2 * sp)


def expected(nits, sdr, peak, content_peak, flat):
    shown_peak = content_peak / REFERENCE * sdr
    shown = roll_off(nits / REFERENCE * sdr, shown_peak, peak)
    if not flat:
        shown = roll_off(shown, min(shown_peak, peak), sdr)
    return min(round(255 * (shown / sdr) ** (1 / 2.2)), 255)


def make(path):
    def code(nits):
        return round(64 + 876 * pq(nits)).to_bytes(2, "little")

    upper = b"".join(code(BARS[x * len(BARS) // WIDTH]) for x in range(WIDTH))
    lower = code(LOWER) * WIDTH
    grey = (512).to_bytes(2, "little") * (WIDTH // 2)
    with open(path, "wb") as out:
        for y in range(HEIGHT):
            out.write(upper if y < HEIGHT // 2 else lower)
        for _ in range(2 * (HEIGHT // 2)):
            out.write(grey)


def read_ppm(path):
    with open(path, "rb") as f:
        data = f.read()
    fields, at = [], 0
    while len(fields) < 4:
        end = at
        while data[end:end + 1] not in (b" ", b"\n", b"\t", b"\r"):
            end += 1
        fields.append(data[at:end])
        at = end + 1
    assert fields[0] == b"P6" and fields[3] == b"255", fields
    return int(fields[1]), int(fields[2]), data[at:]


def check(path, sdr, peak, content_peak, flat):
    width, height, pixels = read_ppm(path)

    def at(x, y):
        i = (y * width + x) * 3
        return tuple(pixels[i:i + 3])

    bad = 0
    print(f"{path}: {width}x{height}, SDR white {sdr:g}, peak {peak:g}, content peak {content_peak:g}"
          + (", no roll-off for the capture" if flat else ""))
    rows = [(f"{nits:>5} cd/m²", nits, int((i + 0.5) * width / len(BARS)), height // 4)
            for i, nits in enumerate(BARS)]
    rows += [(f"lower {side}", LOWER, x, height * 3 // 4)
             for side, x in (("left", width // 20), ("right", width - width // 20))]
    for label, nits, x, y in rows:
        want = expected(nits, sdr, peak, content_peak, flat)
        got = at(x, y)
        off = any(abs(c - want) > CODES for c in got)
        bad += off
        print(f"  {label:>12}: expected {want:3}, captured {got}{'   <-- off' if off else ''}")
    print(f"{len(rows) - bad}/{len(rows)} as expected")
    return 1 if bad else 0


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "make":
        make(sys.argv[2])
        return 0
    if len(sys.argv) >= 5 and sys.argv[1] == "check":
        content_peak = float(sys.argv[5]) if len(sys.argv) > 5 else 1000.0
        flat = len(sys.argv) > 6 and sys.argv[6] == "flat"
        return check(sys.argv[2], float(sys.argv[3]), float(sys.argv[4]), content_peak, flat)
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
