#!/usr/bin/env python3
"""Write ICC test fixtures; with --reference also write lcms2 reference values.

Python 3 standard library only. Output is deterministic (fixed date, fixed
random seeds, no timestamps, no host or user paths).

Usage: python3 make.py [--reference]
"""
import hashlib
import math
import os
import random
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TRANSICC = '/usr/bin/transicc'
SYSTEM_PROFILES = [
    '/usr/share/ghostscript/iccprofiles/srgb.icc',
    '/usr/share/ghostscript/iccprofiles/a98.icc',
    '/usr/share/ghostscript/iccprofiles/rommrgb.icc',
]

V2 = 0x02400000
V4 = 0x04300000
D50 = (0.9642, 1.0, 0.8249)
D65_WTPT = (0.9505, 1.0, 1.0891)   # value written to wtpt
D65_XY = (0.3127, 0.3290)          # white used for RGB->XYZ and adaptation
COPYRIGHT = 'Public domain test fixture'

SRGB_PARA = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]

PRIMARIES = {
    '709': ((0.64, 0.33), (0.30, 0.60), (0.15, 0.06)),
    'p3': ((0.680, 0.320), (0.265, 0.690), (0.150, 0.060)),
    'adobe': ((0.64, 0.33), (0.21, 0.71), (0.15, 0.06)),
}


# ---------------------------------------------------------------- math

def matmul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)]
            for i in range(3)]


def matvec(m, v):
    return [sum(m[i][k] * v[k] for k in range(3)) for i in range(3)]


def inv3(m):
    a, b, c = m[0]
    d, e, f = m[1]
    g, h, i = m[2]
    A = e * i - f * h
    B = -(d * i - f * g)
    C = d * h - e * g
    det = a * A + b * B + c * C
    D = -(b * i - c * h)
    E = a * i - c * g
    F = -(a * h - b * g)
    G = b * f - c * e
    H = -(a * f - c * d)
    I = a * e - b * d
    return [[A / det, D / det, G / det],
            [B / det, E / det, H / det],
            [C / det, F / det, I / det]]


MB = [[0.8951, 0.2664, -0.1614],
      [-0.7502, 1.7135, 0.0367],
      [0.0389, -0.0685, 1.0296]]


def bradford(src, dst):
    """Full Bradford adaptation matrix from white src to white dst (XYZ)."""
    rs = matvec(MB, src)
    rd = matvec(MB, dst)
    scale = [[rd[0] / rs[0], 0, 0], [0, rd[1] / rs[1], 0], [0, 0, rd[2] / rs[2]]]
    return matmul(inv3(MB), matmul(scale, MB))


def xy_to_xyz(x, y):
    return [x / y, 1.0, (1.0 - x - y) / y]


def colorants(name):
    """Return ([rXYZ, gXYZ, bXYZ] adapted D65->D50, chad matrix)."""
    prim = PRIMARIES[name]
    cols = [xy_to_xyz(x, y) for x, y in prim]
    m = [[cols[0][i], cols[1][i], cols[2][i]] for i in range(3)]
    s = matvec(inv3(m), xy_to_xyz(*D65_XY))
    rgb2xyz = [[m[i][j] * s[j] for j in range(3)] for i in range(3)]
    chad = bradford(xy_to_xyz(*D65_XY), list(D50))
    adapted = matmul(chad, rgb2xyz)
    out = [[adapted[i][j] for i in range(3)] for j in range(3)]
    return out, chad


def _sanity():
    expect = {0: (0.4361, 0.2225, 0.0139),
              1: (0.3851, 0.7169, 0.0971),
              2: (0.1431, 0.0606, 0.7141)}
    cols, _ = colorants('709')
    for k, want in expect.items():
        for got, w in zip(cols[k], want):
            if abs(got - w) > 5e-4:
                raise SystemExit('BT.709 colorant sanity check failed: %r vs %r'
                                 % (cols[k], want))


# ---------------------------------------------------------------- encoders

def rnd(x):
    return int(math.floor(x + 0.5))


def u16(v):
    return struct.pack('>H', v)


def u32(v):
    return struct.pack('>I', v)


def s15(v):
    return struct.pack('>i', rnd(v * 65536))


def clamp01(v):
    return max(0.0, min(1.0, v))


def xyz_tag(x, y, z):
    return b'XYZ ' + b'\0' * 4 + s15(x) + s15(y) + s15(z)


def curv_identity():
    return b'curv' + b'\0' * 4 + u32(0)


def curv_gamma(g):
    return b'curv' + b'\0' * 4 + u32(1) + u16(rnd(g * 256))


def curv_sampled(f, n):
    vals = [rnd(clamp01(f(i / (n - 1))) * 65535) for i in range(n)]
    return b'curv' + b'\0' * 4 + u32(n) + b''.join(u16(v) for v in vals)


def para(ftype, params):
    return (b'para' + b'\0' * 4 + u16(ftype) + u16(0)
            + b''.join(s15(p) for p in params))


def sf32(matrix):
    flat = [matrix[i][j] for i in range(3) for j in range(3)]
    return b'sf32' + b'\0' * 4 + b''.join(s15(v) for v in flat)


def desc_v2(text):
    ascii_nul = text.encode('ascii') + b'\0'
    return (b'desc' + b'\0' * 4 + u32(len(ascii_nul)) + ascii_nul
            + u32(0) + u32(0) + u16(0) + b'\0' + b'\0' * 67)


def text_tag(text):
    return b'text' + b'\0' * 4 + text.encode('ascii') + b'\0'


def mluc(text):
    s = text.encode('utf-16-be')
    return (b'mluc' + b'\0' * 4 + u32(1) + u32(12) + b'enUS'
            + u32(len(s)) + u32(28) + s)


def vcgt_table(channels, bytes_per_entry):
    """channels: list of lists of already-quantised integer entries."""
    nent = len(channels[0])
    out = (b'vcgt' + b'\0' * 4 + u32(0)
           + u16(len(channels)) + u16(nent) + u16(bytes_per_entry))
    for ch in channels:
        for v in ch:
            out += u16(v) if bytes_per_entry == 2 else struct.pack('>B', v)
    return out


def vcgt_formula(p):
    return b'vcgt' + b'\0' * 4 + u32(1) + b''.join(s15(v) for v in p)


# ---------------------------------------------------------------- container

def header(size, version, cls, cs):
    h = (u32(size) + b'\0' * 4 + u32(version)
         + cls.encode('ascii') + cs.encode('ascii') + b'XYZ '
         + struct.pack('>6H', 2026, 1, 1, 0, 0, 0) + b'acsp'
         + b'\0' * 4 + b'\0' * 4 + b'\0' * 4 + b'\0' * 4   # platform, flags, manufacturer, model
         + b'\0' * 8                                       # attributes
         + u32(1)                                          # rendering intent (relative colorimetric)
         + struct.pack('>III', 0x0000F6D6, 0x00010000, 0x0000D32D)
         + b'\0' * 4                                       # creator
         + b'\0' * 16                                      # profile id
         + b'\0' * 28)                                     # reserved
    assert len(h) == 128, len(h)
    return h


def make_profile(version, cls, cs, tags, rxyz_at_end=False, size_delta=0):
    """tags: list of (signature, blob, share_key). Equal share_key -> same offset."""
    table_len = 4 + 12 * len(tags)
    off = 128 + table_len
    body = bytearray()
    placed = {}
    entries = []
    for sig, blob, key in tags:
        if key is not None and key in placed:
            o, s = placed[key]
        else:
            o, s = off, len(blob)
            pad = (-len(blob)) % 4
            body += blob + b'\0' * pad
            off += len(blob) + pad
            if key is not None:
                placed[key] = (o, s)
        entries.append([sig, o, s])
    total = 128 + table_len + len(body)
    if rxyz_at_end:
        for e in entries:
            if e[0] == 'rXYZ':
                e[1] = total - 8
    table = u32(len(entries)) + b''.join(
        sig.encode('ascii') + u32(o) + u32(s) for sig, o, s in entries)
    out = header(total + size_delta, version, cls, cs) + table + bytes(body)
    assert len(out) == total
    return out


# ---------------------------------------------------------------- fixtures

def _colour_tags(name, wtpt, chad=False):
    cols, chad_m = colorants(name)
    tags = []
    if chad:
        tags.append(('chad', sf32(chad_m), None))
    tags += [
        ('wtpt', xyz_tag(*wtpt), None),
        ('rXYZ', xyz_tag(*cols[0]), None),
        ('gXYZ', xyz_tag(*cols[1]), None),
        ('bXYZ', xyz_tag(*cols[2]), None),
    ]
    return tags


def fx_srgb_v4_para():
    tags = [('desc', mluc('Test sRGB v4'), None),
            ('cprt', mluc(COPYRIGHT), None)]
    tags += _colour_tags('709', D50, chad=True)
    tags += [('rTRC', para(3, SRGB_PARA), None),
             ('gTRC', para(3, SRGB_PARA), None),
             ('bTRC', para(3, SRGB_PARA), None)]
    return make_profile(V4, 'mntr', 'RGB ', _reorder(tags))


def p3_v2_tags(desc='Test P3 gamma 2.2'):
    tags = [('desc', desc_v2(desc), None),
            ('cprt', text_tag(COPYRIGHT), None)]
    tags += _colour_tags('p3', D65_WTPT)
    tags += [('rTRC', curv_gamma(2.2), None),
             ('gTRC', curv_gamma(2.2), None),
             ('bTRC', curv_gamma(2.2), None)]
    return tags


def fx_p3_v2_gamma22():
    return make_profile(V2, 'mntr', 'RGB ', p3_v2_tags())


def fx_wide_v2_table_vcgt():
    red = [rnd(clamp01(x) * 65535) for x in (i / 255 for i in range(256))]
    green = [rnd(clamp01(0.95 * (i / 255) ** 1.05) * 65535) for i in range(256)]
    blue = [rnd(clamp01(0.90 * (i / 255) ** 1.10) * 65535) for i in range(256)]
    tags = [('desc', desc_v2('Test wide table'), None),
            ('cprt', text_tag(COPYRIGHT), None)]
    tags += _colour_tags('adobe', D65_WTPT)
    tags += [('rTRC', curv_sampled(lambda x: x ** 2.4, 256), None),
             ('gTRC', curv_sampled(lambda x: x ** 2.2, 256), None),
             ('bTRC', curv_sampled(lambda x: x ** 2.0, 256), None),
             ('vcgt', vcgt_table([red, green, blue], 2), None)]
    return make_profile(V2, 'mntr', 'RGB ', tags)


def fx_bt709_v2_linear():
    tags = [('desc', desc_v2('Test linear BT.709'), None),
            ('cprt', text_tag(COPYRIGHT), None)]
    tags += _colour_tags('709', D65_WTPT)
    tags += [('rTRC', curv_identity(), None),
             ('gTRC', curv_identity(), None),
             ('bTRC', curv_identity(), None)]
    return make_profile(V2, 'mntr', 'RGB ', tags)


def fx_p3_v4_para_types():
    tags = [('desc', mluc('Test P3 parametric'), None),
            ('cprt', mluc(COPYRIGHT), None)]
    tags += _colour_tags('p3', D50, chad=True)
    tags += [('rTRC', para(0, [2.6]), None),
             ('gTRC', para(1, [2.2, 0.9, 0.1]), None),
             ('bTRC', para(4, SRGB_PARA + [0.0, 0.0]), None),
             ('vcgt', vcgt_formula([1.0, 0.0, 1.0,
                                    1.1, 0.0, 0.9,
                                    0.9, 0.02, 1.0]), None)]
    return make_profile(V4, 'mntr', 'RGB ', tags)


def fx_shared_trc_v2():
    trc = curv_sampled(
        lambda x: x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4,
        1024)
    vcg = [rnd(255 * (i / 255) ** 0.9) for i in range(256)]
    tags = [('desc', desc_v2('Test shared curve'), None),
            ('cprt', text_tag(COPYRIGHT), None)]
    tags += _colour_tags('709', D65_WTPT)
    tags += [('rTRC', trc, 'trc'),
             ('gTRC', trc, 'trc'),
             ('bTRC', trc, 'trc'),
             ('vcgt', vcgt_table([vcg], 1), None)]
    return make_profile(V2, 'mntr', 'RGB ', tags)


def inv_cmyk():
    return make_profile(V2, 'prtr', 'CMYK', p3_v2_tags('Test invalid CMYK'))


def inv_lut_only():
    tags = [('desc', desc_v2('Test LUT only'), None),
            ('cprt', text_tag(COPYRIGHT), None),
            ('wtpt', xyz_tag(*D50), None),
            ('A2B0', b'mft2' + b'\0' * 44, None)]
    return make_profile(V2, 'mntr', 'RGB ', tags)


def inv_tag_out_of_bounds():
    return make_profile(V2, 'mntr', 'RGB ', p3_v2_tags(), rxyz_at_end=True)


def inv_size_field(good):
    return make_profile(V2, 'mntr', 'RGB ', p3_v2_tags(), size_delta=4096)


def _reorder(tags):
    """Keep the required tags in a fixed, readable order (already in order)."""
    return tags


VALID = [
    ('srgb-v4-para.icc', fx_srgb_v4_para),
    ('p3-v2-gamma22.icc', fx_p3_v2_gamma22),
    ('wide-v2-table-vcgt.icc', fx_wide_v2_table_vcgt),
    ('bt709-v2-linear.icc', fx_bt709_v2_linear),
    ('p3-v4-para-types.icc', fx_p3_v4_para_types),
    ('shared-trc-v2.icc', fx_shared_trc_v2),
]


def write_fixtures():
    blobs = {}
    for name, fn in VALID:
        blobs[name] = fn()
    p3 = blobs['p3-v2-gamma22.icc']
    blobs['invalid-cmyk.icc'] = inv_cmyk()
    blobs['invalid-lut-only.icc'] = inv_lut_only()
    blobs['invalid-tag-out-of-bounds.icc'] = inv_tag_out_of_bounds()
    blobs['invalid-truncated.icc'] = p3[:200]
    blobs['invalid-size-field.icc'] = inv_size_field(p3)
    for name, data in blobs.items():
        with open(os.path.join(HERE, name), 'wb') as f:
            f.write(data)
        print('wrote %-30s %6d bytes' % (name, len(data)))


# ---------------------------------------------------------------- reading back

def read_vcgt(path):
    """Parse the vcgt tag from the file as stored (for reference values)."""
    with open(path, 'rb') as f:
        data = f.read()
    n = struct.unpack('>I', data[128:132])[0]
    tag = None
    for i in range(n):
        base = 132 + 12 * i
        sig = data[base:base + 4]
        off, size = struct.unpack('>II', data[base + 4:base + 12])
        if sig == b'vcgt':
            tag = data[off:off + size]
            break
    if tag is None or tag[:4] != b'vcgt':
        raise RuntimeError('no vcgt in ' + path)
    kind = struct.unpack('>I', tag[8:12])[0]
    if kind == 0:
        nch, nent, bpe = struct.unpack('>HHH', tag[12:18])
        p = 18
        chans = []
        for _ in range(nch):
            vals = []
            for _ in range(nent):
                if bpe == 2:
                    vals.append(struct.unpack('>H', tag[p:p + 2])[0] / 65535.0)
                    p += 2
                else:
                    vals.append(tag[p] / 255.0)
                    p += 1
            chans.append(vals)
        return ('table', chans)
    params = [struct.unpack('>i', tag[12 + 4 * k:16 + 4 * k])[0] / 65536.0
              for k in range(9)]
    return ('formula', params)


def _interp(vals, x):
    n = len(vals)
    pos = x * (n - 1)
    i0 = int(math.floor(pos))
    i1 = min(i0 + 1, n - 1)
    f = pos - i0
    return vals[i0] + (vals[i1] - vals[i0]) * f


def vcgt_lines(name):
    kind, data = read_vcgt(os.path.join(HERE, name))
    out = []
    for k in range(11):
        x = k / 10.0
        if kind == 'table':
            chans = data
            if len(chans) == 1:
                r = g = b = _interp(chans[0], x)
            else:
                r = _interp(chans[0], x)
                g = _interp(chans[1], x)
                b = _interp(chans[2], x)
        else:
            p = data
            r = p[1] + (p[2] - p[1]) * x ** p[0]
            g = p[4] + (p[5] - p[4]) * x ** p[3]
            b = p[7] + (p[8] - p[7]) * x ** p[6]
        out.append('vcgt %s %.8f %.8f %.8f %.8f' % (name, x, r, g, b))
    return out


# ---------------------------------------------------------------- transicc

def transicc(src, dst, lines):
    cmd = [TRANSICC, '-i', src, '-o', dst, '-t', '1', '-n']
    p = subprocess.run(cmd, input=''.join(l + '\n' for l in lines),
                       capture_output=True, text=True, cwd=HERE)
    combined = p.stdout + '\n' + p.stderr
    if p.returncode != 0 or 'fatal' in combined.lower() or 'error' in combined.lower():
        err = [l for l in combined.splitlines() if 'error' in l.lower()]
        raise RuntimeError('transicc %s -> %s failed (rc=%d): %s'
                           % (src, dst, p.returncode, '; '.join(err) or combined.strip()))
    out = [l for l in p.stdout.splitlines()
           if l.strip() and not l.startswith(('LittleCMS', 'Copyright'))]
    if len(out) != len(lines):
        raise RuntimeError('transicc %s -> %s: %d lines out for %d in'
                           % (src, dst, len(out), len(lines)))
    return [[float(t) for t in l.split()] for l in out]


def fwd_inputs():
    base = [(0, 0, 0), (1, 1, 1), (1, 0, 0), (0, 1, 0), (0, 0, 1),
            (0.1,) * 3, (0.25,) * 3, (0.5,) * 3, (0.75,) * 3, (0.9,) * 3,
            (0.02,) * 3, (0.004,) * 3]
    rng = random.Random(1234)
    for _ in range(12):
        base.append(tuple(round(rng.random(), 6) for _ in range(3)))
    assert len(base) == 24
    return base


def link_inputs():
    base = [(0, 0, 0), (1, 1, 1), (1, 0, 0), (0, 1, 0), (0, 0, 1),
            (0.5,) * 3, (0.18,) * 3, (0.01,) * 3]
    rng = random.Random(99)
    for _ in range(8):
        base.append(tuple(round(rng.random(), 6) for _ in range(3)))
    assert len(base) == 16
    return base


def fmt_rgb_in(ins):
    return ['%.10f %.10f %.10f' % (r * 255, g * 255, b * 255) for r, g, b in ins]


def fwd_inv_lines(name, label):
    """Return (fwd lines, inv lines) for one profile path `name`."""
    ins = fwd_inputs()
    raw = transicc(name, '*XYZ', fmt_rgb_in(ins))
    fwd = []
    xyz_norm = []
    for (r, g, b), (X, Y, Z) in zip(ins, raw):
        n = [X / 100, Y / 100, Z / 100]
        xyz_norm.append(n)
        fwd.append('fwd %s %.8f %.8f %.8f %.8f %.8f %.8f'
                   % (label, r, g, b, n[0], n[1], n[2]))
    # inverse: feed back the printed (8-decimal) normalised XYZ, scaled to transicc's 0..100
    xyz_in = ['%.10f %.10f %.10f' % tuple(float('%.8f' % v) * 100 for v in n)
              for n in xyz_norm]
    back = transicc('*XYZ', name, xyz_in)
    inv = []
    for n, (r, g, b) in zip(xyz_norm, back):
        inv.append('inv %s %.8f %.8f %.8f %.8f %.8f %.8f'
                   % (label, n[0], n[1], n[2], r / 255, g / 255, b / 255))
    return fwd, inv


def link_lines(label):
    ins = link_inputs()
    out = transicc('bt709-v2-linear.icc', label, fmt_rgb_in(ins))
    lines = []
    for (r, g, b), (r2, g2, b2) in zip(ins, out):
        lines.append('link bt709-v2-linear.icc %s %.8f %.8f %.8f %.8f %.8f %.8f'
                     % (label, r, g, b, r2 / 255, g2 / 255, b2 / 255))
    return lines


def write_reference():
    header_lines = [
        '# lcms2 reference values, produced by make.py --reference via',
        '# /usr/bin/transicc (transicc 5.1, lcms2 2.20), flags: -i <src> -o <dst> -t 1 -n',
        '# (relative colorimetric, no black point compensation, unbounded, no -q).',
        '# fwd/inv: device RGB normalised 0..1 (transicc input 0..255, fed value*255 with',
        '# 10 decimals); XYZ normalised so white Y=1 (transicc output 0..100, divided by 100).',
        '# transicc prints 4 decimals, so values carry about 1e-6 resolution.',
        '# inv inputs are the printed fwd XYZ values (8 decimals) fed back scaled by 100.',
        '# link: linear BT.709 RGB in (transicc 0..255 input), device RGB out.',
        '# vcgt lines are computed in Python from the vcgt values as stored in the file;',
        '# lcms2 does not apply vcgt.',
    ]
    out = list(header_lines)
    for name, _ in VALID:
        if name not in ('srgb-v4-para.icc', 'p3-v2-gamma22.icc',
                        'wide-v2-table-vcgt.icc', 'p3-v4-para-types.icc',
                        'shared-trc-v2.icc'):
            continue
        path = os.path.join(HERE, name)
        fwd, inv = fwd_inv_lines(name, name)
        out += fwd + inv
        out += link_lines(name)
        if name in ('wide-v2-table-vcgt.icc', 'p3-v4-para-types.icc', 'shared-trc-v2.icc'):
            out += vcgt_lines(name)
    with open(os.path.join(HERE, 'reference.txt'), 'w') as f:
        f.write('\n'.join(out) + '\n')
    print('wrote reference.txt (%d lines)' % len(out))

    sys_out = ['# lcms2 reference values for system profiles (fwd/inv only),',
               '# produced by make.py --reference via /usr/bin/transicc, same flags',
               '# and scales as reference.txt. Profiles are read in place, not copied.']
    for path in SYSTEM_PROFILES:
        try:
            with open(path, 'rb') as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            fwd, inv = fwd_inv_lines(path, path)
        except (OSError, RuntimeError) as e:
            print('SKIPPED %s: %s' % (path, e), file=sys.stderr)
            sys_out.append('# SKIPPED %s: %s' % (path, e))
            continue
        sys_out += ['sha256 %s %s' % (path, digest)] + fwd + inv
    with open(os.path.join(HERE, 'reference-system.txt'), 'w') as f:
        f.write('\n'.join(sys_out) + '\n')
    print('wrote reference-system.txt')


def main(argv):
    _sanity()
    write_fixtures()
    if '--reference' in argv:
        write_reference()


if __name__ == '__main__':
    main(sys.argv[1:])
