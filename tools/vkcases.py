#!/usr/bin/env python3
"""Test colours for the Vulkan swapchain check (tools/e2e-vk.sh).

    vkcases.py make <cases file>      write the cases for vk-inner.sh
    vkcases.py check <capture dir>    compare the captures

Every colour is shown four ways: as plain sRGB, as scRGB with 1.0 = 80 cd/m2
(VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT), and as PQ / BT.2020 with SDR white
at 203 cd/m2 (VK_COLOR_SPACE_HDR10_ST2084_EXT) twice: once with HDR metadata
saying the content peaks at SDR white ("pq203") and once without metadata
("pq"). sRGB, scRGB and pq203 have to come out the same. Without metadata the
compositor assumes a 1000 cd/m2 peak and, on a target without headroom,
compresses the top of the range to make room for it: those captures may only
be darker, and are printed for reference.
"""
import os
import sys

from PIL import Image

COLOURS = [
    (255, 255, 255), (128, 128, 128), (32, 32, 32), (255, 0, 0), (0, 255, 0),
    (0, 0, 255), (200, 150, 100), (20, 40, 60),
]
# VKCASES_ONLY=128-128-128,255-0-0 keeps just those colours (slow clients).
if os.environ.get("VKCASES_ONLY"):
    COLOURS = [c for c in COLOURS if "-".join(map(str, c)) in os.environ["VKCASES_ONLY"].split(",")]
MODES = ("srgb", "scrgb", "pq203", "pq")
EXACT = ("srgb", "scrgb", "pq203")
REFERENCE_NITS = 203.0
SCRGB_UNIT_NITS = 80.0
# BT.709 -> BT.2020, linear light
TO_2020 = (
    (0.6274039, 0.3292830, 0.0433131),
    (0.0690973, 0.9195404, 0.0113623),
    (0.0163914, 0.0880133, 0.8955953),
)
# Channels this close in 8-bit codes always count as equal.
CODES = 3
TOLERANCE = 0.004


def linear(code):
    # The compositor decodes sRGB surfaces as gamma 2.2.
    return (code / 255.0) ** 2.2


def pq(nits):
    m1, m2 = 2610 / 16384, 2523 / 4096 * 128
    c1, c2, c3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32
    y = max(nits, 0.0) / 10000.0
    return ((c1 + c2 * y**m1) / (1 + c3 * y**m1)) ** m2


def values(mode, colour):
    lin = [linear(c) for c in colour]
    if mode == "srgb":
        return [c / 255.0 for c in colour]
    if mode == "scrgb":
        return [v * REFERENCE_NITS / SCRGB_UNIT_NITS for v in lin]
    wide = [sum(m * v for m, v in zip(row, lin)) for row in TO_2020]
    return [pq(v * REFERENCE_NITS) for v in wide]


def name(mode, colour):
    return f"{mode}-{colour[0]:03d}-{colour[1]:03d}-{colour[2]:03d}"


def make(path):
    with open(path, "w") as out:
        for colour in COLOURS:
            for mode in MODES:
                r, g, b = values(mode, colour)
                if mode == "pq203":
                    out.write(f"{name(mode, colour)} pq {r:.6f} {g:.6f} {b:.6f} {REFERENCE_NITS:g}\n")
                else:
                    out.write(f"{name(mode, colour)} {mode} {r:.6f} {g:.6f} {b:.6f}\n")
        # A highlight: PQ white at 1000 cd/m2, about five times SDR white.
        v = pq(1000.0)
        out.write(f"pq-highlight pq {v:.6f} {v:.6f} {v:.6f}\n")


def centre(path):
    im = Image.open(path).convert("RGB")
    w, h = im.size
    # VKCASES_AT=0.5,0.3: where the window is, as a share of the capture
    # (a window on a large output does not cover the middle).
    fx, fy = (float(v) for v in os.environ.get("VKCASES_AT", "0.5,0.5").split(","))
    x, y = int(w * fx), int(h * fy)
    box = [im.getpixel((x + dx, y + dy)) for dx in (-8, 0, 8) for dy in (-8, 0, 8)]
    if len(set(box)) != 1:
        print(f"{path}: centre is not one flat colour: {sorted(set(box))}")
    return box[4]


def check(directory):
    bad = 0
    worst = 0.0
    for colour in COLOURS:
        shown = {mode: centre(f"{directory}/{name(mode, colour)}.ppm") for mode in MODES}
        line = f"{colour}: " + "  ".join(f"{mode} {shown[mode]}" for mode in MODES)
        off = False
        for mode in EXACT:
            # sRGB against the colour asked for, the others against sRGB.
            want = colour if mode == "srgb" else shown["srgb"]
            for i, j in zip(want, shown[mode]):
                diff = abs(linear(i) - linear(j))
                worst = max(worst, diff)
                off = off or (abs(i - j) > CODES and diff > TOLERANCE)
        # Compressed, so never brighter than sRGB (gamut mapping may lift a
        # channel that was zero by a few codes).
        off = off or any(j > i + 12 for i, j in zip(shown["srgb"], shown["pq"]))
        bad += off
        print(line + ("   <-- differs" if off else ""))
    print(f"highlight (PQ 1000 cd/m2): {centre(f'{directory}/pq-highlight.ppm')}")
    print(f"{len(COLOURS) - bad}/{len(COLOURS)} colours match, worst linear diff {worst:.4f}")
    return 1 if bad else 0


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "make":
        make(sys.argv[2])
        return 0
    if len(sys.argv) == 3 and sys.argv[1] == "check":
        return check(sys.argv[2])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
