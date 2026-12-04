#!/usr/bin/env python3
"""Test pattern for end-to-end colour checks, and the comparison of two
captures of it.

  patches.py make <out.png> [width height]
  patches.py make-pq <out.raw> [width height]
  patches.py compare <a.ppm> <b.ppm> [tolerance]
  patches.py gamut <sdr.ppm> <tagged.ppm> <percent> [tolerance]
  ... --rolled <sdr nits> <peak nits> <content peak or trace>

The pattern is a grid of flat patches (greys, primaries, secondaries and a
few mixed colours). `compare` samples the centre of every patch in both
captures, prints the patches that differ and exits 1 if there are any. A patch
differs when a channel is off by more than 3 codes and by more than the
tolerance in linear light (gamma 2.2 decoded, 1.0 = white; default 0.004).
Both, because content that went through a PQ buffer comes back with rounding
errors that are invisible but many 8-bit codes wide near black, while near
white a single code is already 0.009 in linear light.

`make-pq` writes the same pattern as HDR video: one raw frame (yuv420p10le,
no header) in BT.2020 primaries and PQ, as limited-range YCbCr with the
BT.2020 matrix, the pattern's white at 203 cd/m² (the reference white of PQ
content), so that a compositor showing it gives the pattern back. The
pattern's codes are taken as gamma 2.2, as `compare` does. The frame is
written here and not converted by ffmpeg from RGB: its conversion is two
10-bit codes too bright.

`gamut` is for an HDR output with the wide-gamut setting at <percent>: a
capture there is in the compositor's stretched primaries, so the pattern shown
as plain SDR keeps its values while the same pattern shown as tagged content
(PQ / BT.2020) must come out as BT.709 colours expressed in those primaries.
It predicts the second capture from the first and compares like `compare`.

`--rolled`, after the arguments of `compare` or `gamut`, is for a second
capture taken while HDR content was on an HDR output: the compositor rolls
such a frame off as a whole, from the brightest the content gets on that
output down to SDR white, so the pattern's white is no longer 255 in it. The
first capture (after the prediction of `gamut`) is put through that roll-off
before the comparison. The output's SDR brightness and peak are given, and
either the content's peak in cd/m² or the client's WAYLAND_DEBUG trace, from
which it is taken as the compositor takes it (max_cll, else the mastering
display's, else 1000 for PQ and HLG, over the reference white).
"""
import re
import sys

from PIL import Image

COLS, ROWS = 8, 5
# Channels this close in 8-bit codes always count as equal.
CODES = 3


def colours():
    out = [(v, v, v) for v in (0, 16, 32, 64, 96, 128, 160, 192, 224, 255)]
    for v in (255, 128, 64):
        out += [(v, 0, 0), (0, v, 0), (0, 0, v), (v, v, 0), (0, v, v), (v, 0, v)]
    out += [
        (255, 128, 0), (128, 255, 0), (0, 255, 128), (0, 128, 255),
        (128, 0, 255), (255, 0, 128), (200, 150, 100), (100, 150, 200),
        (240, 240, 200), (60, 40, 20), (20, 40, 60), (180, 60, 60),
    ]
    assert len(out) == COLS * ROWS, len(out)
    return out


def centres(width, height):
    for i in range(COLS * ROWS):
        col, row = i % COLS, i // COLS
        yield (
            int((col + 0.5) * width / COLS),
            int((row + 0.5) * height / ROWS),
        )


def make(path, width, height):
    im = Image.new("RGB", (width, height))
    px = im.load()
    cs = colours()
    for y in range(height):
        row = min(y * ROWS // height, ROWS - 1)
        for x in range(width):
            col = min(x * COLS // width, COLS - 1)
            px[x, y] = cs[row * COLS + col]
    im.save(path)


def linear(code):
    return (code / 255.0) ** 2.2


def pq(nits):
    """SMPTE ST 2084, cd/m² -> signal."""
    m1, m2 = 2610 / 16384, 2523 / 4096 * 128
    c1, c2, c3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32
    y = (max(nits, 0.0) / 10000.0) ** m1
    return ((c1 + c2 * y) / (1 + c3 * y)) ** m2


def pq_eotf(signal):
    """SMPTE ST 2084, signal -> cd/m²."""
    m1, m2 = 2610 / 16384, 2523 / 4096 * 128
    c1, c2, c3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32
    p = max(signal, 0.0) ** (1 / m2)
    return 10000.0 * (max(p - c1, 0.0) / (c2 - c3 * p)) ** (1 / m1)


def headroom(source):
    """How far above its reference white the content goes: from a number
    (peak in cd/m², reference white 203) or from what a client's trace says
    it set (cosmic-comp-color, ImageDescription::content_peak)."""
    try:
        return max(float(source) / 203.0, 1.0)
    except ValueError:
        pass
    with open(source, "rb") as f:
        trace = f.read().decode("utf-8", "replace")

    def last(pattern):
        found = re.findall(pattern, trace)
        return found[-1] if found else None

    tf = last(r"set_tf_named\((\d+)\)")
    hdr = tf in ("11", "13")  # st2084_pq, hlg
    lum = last(r"set_luminances\((\d+), (\d+), (\d+)\)")
    reference = float(lum[2]) if lum else (203.0 if hdr else 80.0)
    cll = last(r"set_max_cll\((\d+)\)")
    mastering = last(r"set_mastering_luminance\((\d+), (\d+)\)")
    if cll and float(cll) > 0:
        peak = float(cll)
    elif mastering:
        peak = float(mastering[1])
    elif hdr:
        peak = 1000.0
    else:
        peak = float(lum[1]) if lum else reference
    return max(peak / reference, 1.0)


def rolled(sdr, peak, source):
    """The capture roll-off of the compositor (capture.frag): BT.2390 by the
    largest channel, from the frame's peak to SDR white."""
    src = min(headroom(source) * sdr, peak)

    def predict(pixel):
        nits = [linear(c) * sdr for c in pixel]
        m = max(nits)
        if src <= sdr or m <= 1e-6:
            return pixel
        sp = pq(src)
        e1 = min(pq(m) / sp, 1.0)
        max_lum = pq(sdr) / sp
        ks = 1.5 * max_lum - 0.5
        if e1 < ks:
            return pixel
        t = (e1 - ks) / (1.0 - ks)
        t2, t3 = t * t, t * t * t
        e2 = (2 * t3 - 3 * t2 + 1) * ks + (t3 - 2 * t2 + t) * (1 - ks) + (-2 * t3 + 3 * t2) * max_lum
        k = pq_eotf(e2 * sp) / m
        return tuple(round(min(max(n * k / sdr, 0.0), 1.0) ** (1 / 2.2) * 255) for n in nits)

    print(f"second capture rolled off from {src:g} to {sdr:g} cd/m²" if src > sdr
          else "no roll-off: the content does not go above SDR white")
    return predict


def make_pq(path, width, height, white=203.0):
    matrix = mul(inverse(to_xyz(BT2020)), to_xyz(BT709))
    kr, kb = 0.2627, 0.0593
    cells = []
    for colour in colours():
        r, g, b = (pq(v * white) for v in apply(matrix, [linear(c) for c in colour]))
        y = kr * r + (1 - kr - kb) * g + kb * b
        codes = (64 + 876 * y, 512 + 896 * (b - y) / (2 * (1 - kb)), 512 + 896 * (r - y) / (2 * (1 - kr)))
        cells.append([round(c).to_bytes(2, "little") for c in codes])
    with open(path, "wb") as out:
        # luma, then the two chroma planes at half the size each way
        for plane, w, h in ((0, width, height), (1, width // 2, height // 2), (2, width // 2, height // 2)):
            rows = [
                b"".join(cells[row * COLS + min(x * COLS // w, COLS - 1)][plane] for x in range(w))
                for row in range(ROWS)
            ]
            for line in range(h):
                out.write(rows[min(line * ROWS // h, ROWS - 1)])


BT709 = ((0.64, 0.33), (0.30, 0.60), (0.15, 0.06))
BT2020 = ((0.708, 0.292), (0.170, 0.797), (0.131, 0.046))
D65 = (0.3127, 0.3290)


def mul(a, b):
    return [[sum(a[r][k] * b[k][c] for k in range(3)) for c in range(3)] for r in range(3)]


def apply(m, v):
    return [sum(m[r][k] * v[k] for k in range(3)) for r in range(3)]


def inverse(m):
    (a, b, c), (d, e, f), (g, h, i) = m
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    return [
        [(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
        [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
        [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det],
    ]


def to_xyz(primaries):
    """RGB -> XYZ for the given primaries and a D65 white."""
    cols = [(x / y, 1.0, (1 - x - y) / y) for x, y in primaries]
    m = [[cols[c][r] for c in range(3)] for r in range(3)]
    white = (D65[0] / D65[1], 1.0, (1 - D65[0] - D65[1]) / D65[1])
    scale = apply(inverse(m), white)
    return [[m[r][c] * scale[c] for c in range(3)] for r in range(3)]


def stretched(wideness):
    """BT.709 primaries moved towards BT.2020 in xy, as the compositor does."""
    return tuple(
        tuple(a * (1 - wideness) + b * wideness for a, b in zip(p709, p2020))
        for p709, p2020 in zip(BT709, BT2020)
    )


def gamut(sdr_path, tagged_path, percent, tolerance, after=None):
    matrix = mul(inverse(to_xyz(stretched(percent / 100.0))), to_xyz(BT709))

    def predict(pixel):
        lin = apply(matrix, [linear(c) for c in pixel])
        pixel = tuple(round(min(max(v, 0.0), 1.0) ** (1 / 2.2) * 255) for v in lin)
        return after(pixel) if after else pixel

    return compare(sdr_path, tagged_path, tolerance, predict)


def compare(a_path, b_path, tolerance, predict=None):
    a, b = Image.open(a_path).convert("RGB"), Image.open(b_path).convert("RGB")
    if a.size != b.size:
        print(f"size differs: {a.size} vs {b.size}")
        return 1
    worst, worst_codes, bad = 0.0, 0, 0
    for colour, (x, y) in zip(colours(), centres(*a.size)):
        pa, pb = a.getpixel((x, y)), b.getpixel((x, y))
        if predict:
            pa = predict(pa)
        off = False
        for i, j in zip(pa, pb):
            diff = abs(linear(i) - linear(j))
            worst = max(worst, diff)
            worst_codes = max(worst_codes, abs(i - j))
            off = off or (abs(i - j) > CODES and diff > tolerance)
        if off:
            bad += 1
            print(f"patch {colour}: {pa} vs {pb}")
    print(
        f"{COLS * ROWS - bad}/{COLS * ROWS} patches match, "
        f"worst linear diff {worst:.4f}, worst code diff {worst_codes}"
    )
    return 1 if bad else 0


def main():
    if len(sys.argv) >= 3 and sys.argv[1] == "make":
        width = int(sys.argv[3]) if len(sys.argv) > 4 else 1600
        height = int(sys.argv[4]) if len(sys.argv) > 4 else 1000
        make(sys.argv[2], width, height)
        return 0
    if len(sys.argv) >= 3 and sys.argv[1] == "make-pq":
        width = int(sys.argv[3]) if len(sys.argv) > 4 else 1600
        height = int(sys.argv[4]) if len(sys.argv) > 4 else 1000
        make_pq(sys.argv[2], width, height)
        return 0
    roll = None
    if "--rolled" in sys.argv:
        at = sys.argv.index("--rolled")
        if len(sys.argv) != at + 4:
            print(__doc__)
            return 2
        roll = rolled(float(sys.argv[at + 1]), float(sys.argv[at + 2]), sys.argv[at + 3])
        del sys.argv[at:]
    if len(sys.argv) >= 4 and sys.argv[1] == "compare":
        tolerance = float(sys.argv[4]) if len(sys.argv) > 4 else 0.004
        return compare(sys.argv[2], sys.argv[3], tolerance, roll)
    if len(sys.argv) >= 5 and sys.argv[1] == "gamut":
        tolerance = float(sys.argv[5]) if len(sys.argv) > 5 else 0.004
        return gamut(sys.argv[2], sys.argv[3], float(sys.argv[4]), tolerance, roll)
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
