#!/usr/bin/env python3
"""usage: qmp.py <socket> screendump <file.png>
       qmp.py <socket> powerdown | quit
       qmp.py <socket> key <qcode>[-<qcode>...] ...     (ctrl-alt-f2, ret)
       qmp.py <socket> type <text>
       qmp.py <socket> click <x> <y> <width> <height>   (left click; needs usb-tablet)

Talks to a QEMU started with `-qmp unix:<socket>,server=on,wait=off`
(vm.sh does). `screendump` is what the virtual display shows at that moment.
"""
import json
import socket
import sys
import time

KEYS = {' ': 'spc', '\n': 'ret', '-': 'minus', '.': 'dot', '/': 'slash', '=': 'equal',
        ',': 'comma', ';': 'semicolon', "'": 'apostrophe', '\t': 'tab'}


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    s = socket.socket(socket.AF_UNIX)
    s.connect(sys.argv[1])
    f = s.makefile('rw')

    def cmd(name, **args):
        f.write(json.dumps({'execute': name, 'arguments': args}) + '\n')
        f.flush()
        while True:
            r = json.loads(f.readline())
            if 'error' in r:
                sys.exit('qmp %s: %s' % (name, r['error'].get('desc')))
            if 'return' in r:
                return r['return']

    def press(qcodes):
        cmd('send-key', keys=[{'type': 'qcode', 'data': k} for k in qcodes], **{'hold-time': 60})
        time.sleep(0.12)

    json.loads(f.readline())
    cmd('qmp_capabilities')
    what, args = sys.argv[2], sys.argv[3:]
    if what == 'screendump':
        cmd('screendump', filename=args[0], format='png')
    elif what == 'powerdown':
        cmd('system_powerdown')
    elif what == 'quit':
        cmd('quit')
    elif what == 'key':
        for chord in args:
            press(chord.split('-'))
    elif what == 'type':
        for ch in ' '.join(args):
            if ch.isupper():
                press(['shift', ch.lower()])
            else:
                press([KEYS.get(ch, ch)])
    elif what == 'click':
        x, y, w, h = (int(a) for a in args)
        pos = [{'type': 'abs', 'data': {'axis': 'x', 'value': x * 32767 // w}},
               {'type': 'abs', 'data': {'axis': 'y', 'value': y * 32767 // h}}]
        cmd('input-send-event', events=pos)
        time.sleep(0.3)
        for down in (True, False):
            cmd('input-send-event', events=[{'type': 'btn', 'data': {'down': down, 'button': 'left'}}])
            time.sleep(0.15)
    else:
        sys.exit(__doc__)


main()
