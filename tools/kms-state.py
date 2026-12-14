#!/usr/bin/env python3
"""One line per connected connector with what the kernel is sending to it.

  sudo kms-state.py [driver]        driver defaults to nvidia-drm
  sudo kms-state.py --planes [driver]   the planes in use instead
  sudo kms-state.py --power OUTPUT [driver]   0 or 1 for one connector

Reads the atomic state from debugfs (mode, scanout format, Colorspace) and
the HDR_OUTPUT_METADATA blob through `modetest -c`, and which of the CRTC's
DEGAMMA_LUT/CTM/GAMMA_LUT hold a blob through `modetest -p`. None of it needs
DRM master, so this works while a compositor is running.
"""
import glob
import re
import struct
import subprocess
import sys


def debugfs_state(driver):
    for name in glob.glob("/sys/kernel/debug/dri/*/name"):
        try:
            if open(name).read().split()[0] == driver:
                return open(name[: -len("name")] + "state").read()
        except (OSError, IndexError):
            pass
    sys.exit(f"no debugfs state for {driver} (run as root)")


def sections(text):
    """[(kind, name, {key: value})] for plane[..], crtc[..] and connector[..]."""
    out = []
    for line in text.splitlines():
        head = re.match(r"(plane|crtc|connector)\[\d+\]: (\S+)", line)
        if head:
            out.append((head.group(1), head.group(2), {}))
            continue
        if not out:
            continue
        mode = re.match(r'\s+mode: "([^"]+)": (\d+)', line)
        if mode:
            out[-1][2]["mode"] = f"{mode.group(1)}@{mode.group(2)}"
            continue
        pair = re.match(r"\s+([\w-]+)=(.*)", line)
        if pair:
            out[-1][2].setdefault(pair.group(1), pair.group(2).strip())
    return out


def output_power(output, driver):
    """Use the exact DRM minor for qualified connectors, even on like cards."""
    card = re.fullmatch(r"card([0-9]+)-(.+)", output)
    if card:
        output = card[2]
        with open(f"/sys/kernel/debug/dri/{card[1]}/state") as state:
            parts = sections(state.read())
    else:
        parts = sections(debugfs_state(driver))
    for kind, name, fields in parts:
        if kind != "connector" or name != output:
            continue
        crtc = fields.get("crtc")
        if crtc == "(null)":
            return "0"
        for obj, label, props in parts:
            if obj == "crtc" and label == crtc and props.get("active") in ("0", "1"):
                return props["active"]
    sys.exit(f"cannot determine power state for {output}")


def metadata_blobs(driver):
    """{connector name: bytes} from modetest."""
    text = subprocess.run(
        ["modetest", "-M", driver, "-c"], capture_output=True, text=True
    ).stdout
    blobs, name, lines = {}, None, text.splitlines()
    i = 0
    while i < len(lines):
        head = re.match(r"\d+\t\d+\t(?:connected|disconnected)\t(\S+)", lines[i])
        if head:
            name = head.group(1)
        elif name and re.match(r"\t\d+ HDR_OUTPUT_METADATA:", lines[i]):
            data = ""
            i += 1
            while i < len(lines) and not re.match(r"\t\d+ ", lines[i]):
                if re.fullmatch(r"\t+[0-9a-f]+", lines[i]):
                    data += lines[i].strip()
                i += 1
            blobs[name] = bytes.fromhex(data)
            continue
        i += 1
    return blobs


def crtc_luts(driver):
    """{crtc id: "gamma,ctm"} naming the colour blobs set on each CRTC."""
    text = subprocess.run(
        ["modetest", "-M", driver, "-p"], capture_output=True, text=True
    ).stdout
    luts, crtc, prop = {}, None, None
    for line in text.split("Planes:")[0].splitlines():
        head = re.match(r"(\d+)\t\d+\t\(", line)
        name = re.match(r"\t\d+ (\S+):", line)
        if head:
            crtc, prop = head.group(1), None
        elif name:
            prop = name.group(1)
        elif crtc and prop in ("DEGAMMA_LUT", "CTM", "GAMMA_LUT"):
            if re.fullmatch(r"\t+[0-9a-f]+", line):
                luts.setdefault(crtc, {})[prop.split("_")[0].lower()] = True
    return {crtc: ",".join(found) for crtc, found in luts.items()}


def describe(blob):
    if not blob:
        return "hdr=none"
    if len(blob) < 30:
        return f"hdr=short({blob.hex()})"
    eotf = blob[4]
    values = struct.unpack_from("<12H", blob, 6)
    primaries = ",".join(f"{v / 50000:.4f}" for v in values[:8])
    max_lum, min_lum, cll, fall = values[8:]
    return (
        f"hdr=eotf{eotf} max={max_lum} min={min_lum / 10000:g} "
        f"cll={cll} fall={fall} primaries+white={primaries}"
    )


def planes(driver):
    """One line per plane that is on a CRTC: a cursor on its own plane shows
    up here as a small second plane of the CRTC, with its position."""
    for kind, name, f in sections(debugfs_state(driver)):
        if kind == "plane" and f.get("crtc", "(null)") != "(null)":
            print(
                f"{name}: {f['crtc']} fb={f.get('format', '?').split()[0]} "
                f"{f.get('size', '?')} at={f.get('crtc-pos', '?')}"
            )


def main():
    if sys.argv[1:2] == ["--power"]:
        if len(sys.argv) not in (3, 4):
            sys.exit("usage: kms-state.py --power OUTPUT [driver]")
        print(output_power(sys.argv[2], sys.argv[3] if len(sys.argv) == 4 else "nvidia-drm"))
        return
    if "--planes" in sys.argv:
        sys.argv.remove("--planes")
        return planes(sys.argv[1] if len(sys.argv) > 1 else "nvidia-drm")
    driver = sys.argv[1] if len(sys.argv) > 1 else "nvidia-drm"
    parts = sections(debugfs_state(driver))
    blobs = metadata_blobs(driver)
    crtcs = {name: f for kind, name, f in parts if kind == "crtc"}
    ids = dict(re.findall(r"crtc\[(\d+)\]: (\S+)", debugfs_state(driver)))
    luts = {ids.get(i): found for i, found in crtc_luts(driver).items()}
    # the largest plane of a CRTC is its scanout buffer (the others are cursors)
    formats, areas = {}, {}
    for kind, name, f in parts:
        crtc = f.get("crtc", "(null)")
        if kind != "plane" or crtc == "(null)":
            continue
        size = re.match(r"(\d+)x(\d+)", f.get("size", ""))
        area = int(size.group(1)) * int(size.group(2)) if size else 0
        if area >= areas.get(crtc, 0):
            areas[crtc] = area
            formats[crtc] = f"{f.get('format', '?').split()[0]} {f.get('size', '?')}"
    for kind, name, f in parts:
        if kind != "connector":
            continue
        crtc = f.get("crtc", "(null)")
        if crtc == "(null)" and not blobs.get(name) and f.get("colorspace") == "Default":
            continue
        c = crtcs.get(crtc, {})
        print(
            f"{name}: {crtc} active={c.get('active', '-')} mode={c.get('mode', '-')} "
            f"fb={formats.get(crtc, '-')} colorspace={f.get('colorspace', '?')} "
            f"{describe(blobs.get(name, b''))} luts={luts.get(crtc, 'none')}"
        )


if __name__ == "__main__":
    main()
