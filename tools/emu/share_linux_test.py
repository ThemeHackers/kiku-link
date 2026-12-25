"""End-to-end test of an adapter shared with Linux (docs/shared-radio-dev.md): the system's own Bluetooth
stack gets a virtual controller and uses it, while BlueCaster streams through the same adapter.

    sudo env BLUECASTER_EMU_VENV=... python tools/emu/share_linux_test.py [case ...]

The core shares an emulated adapter (emu_sink.py) and streams SBC to the emulated headset, as a user
without rights and with the real helper. The system's Bluetooth service finds the debug peer's LE keyboard
and mouse, and bluetoothctl pairs and connects it. What the kernel's input devices report then has to be
what the peer sent.

Run it in a virtual machine (share_linux_test.sh): it takes the system's Bluetooth service and D-Bus for
itself. It needs:
  - Linux and root; D-Bus and BlueZ (bluetoothd, bluetoothctl), and neither of the two running;
  - the kernel modules hci_vhci, uhid and hid-generic, and for the case system btusb and vhci-hcd
    (Ubuntu: package linux-modules-extra-$(uname -r));
  - setcap, and a temporary folder that is not mounted nosuid (TMPDIR);
  - debug builds of bluecaster-core and bluecaster-hci-open, and what run_test.py needs: the virtual
    environment (setup_env.py) and the decoder tool.
"""

import argparse
import json
import os
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from collections import Counter

import run_test
from emu_usbip import CLASS_DIR, UsbAdapter, controllers
from peer import keys
from peer_tests import HEADSET_ADDRESS, start_peer

NODE = '/dev/vhci'
NOBODY = 65534
SECONDS = 150       # at most: a case stops the core when it is done
BLUETOOTHD = ['/usr/libexec/bluetooth/bluetoothd', '/usr/lib/bluetooth/bluetoothd']
VIRTUAL = '/sys/devices/virtual/bluetooth/'
CAPABILITIES = {'share': 'cap_net_admin,cap_dac_override+ep', 'plain': 'cap_net_admin+ep'}
TEXT = {
    'node': 'Virtual Bluetooth controllers are not available',
    'permission': 'BlueCaster is not allowed to share the adapter yet',
    'helper': "Sharing needs BlueCaster's helper program",
    'service': 'Linux is not using the shared adapter',
}

# linux/input-event-codes.h, by PS/2 scan code where the two differ
EV_SYN, EV_KEY, EV_REL = 0, 1, 2
REL = {0: 'x', 1: 'y', 8: 'wheel'}
EXTENDED = {0x1D: 97, 0x38: 100, 0x47: 102, 0x48: 103, 0x49: 104, 0x4B: 105, 0x4D: 106, 0x4F: 107, 0x50: 108,
            0x51: 109, 0x52: 110, 0x53: 111, 0x5B: 125, 0x5C: 126, 0x5D: 127, 0x37: 99}
CONSUMER = {0xAF: 115, 0xAE: 114, 0xAD: 113, 0xB3: 164}     # by Windows' virtual key
BUTTONS = {'Left': 0x110, 'Right': 0x111, 'Middle': 0x112, 'X1': 0x113, 'X2': 0x114}
EVENT = struct.Struct('llHHi')


def expected_events(reports):
    """What the kernel's input devices have to report, one list per input report that changes something:
    ('key', code, down) and ('x' or 'y' or 'wheel', value). By report ID"""
    found = {1: [], 2: [], 3: []}
    for i, report in enumerate(reports):
        # The state before this report, then what it adds
        same = [r for r in reports[:i] if r[:2] == report[:2]][-1:]
        before = len(keys.expected_record(same))
        # A repeated movement is a new one: only keys and buttons are states
        lines = keys.expected_record(same + [report])[before:]
        group = []
        for line in lines:
            kind, *values = line.split()
            if kind == 'key':
                scan = int(values[0], 16)
                group.append(('key', EXTENDED[scan] if 'ext' in values else scan, values[-1] == 'down'))
            elif kind == 'vk':
                group.append(('key', CONSUMER[int(values[0], 16)], values[1] == 'down'))
            elif kind == 'button':
                group.append(('key', BUTTONS[values[0]], values[1] == 'down'))
            elif kind == 'move':
                group += [(axis, int(v)) for axis, v in zip('xy', values) if int(v)]
            elif kind == 'wheel':
                group.append(('wheel', int(values[0]) // 120))
        if group:
            found[int(report[:2], 16)].append(sorted(group))
    return found


class InputReader:
    """Reads the kernel's input devices that came after `before`, raw and as events"""

    def __init__(self, before):
        self.raw, self.groups, self.names, self.stop = [], {1: [], 2: [], 3: []}, {}, threading.Event()
        self.files = {}
        for name in sorted(self.devices() - before):
            fd = os.open(f'/dev/{name}', os.O_RDONLY | os.O_NONBLOCK)
            self.files[fd] = name
            if 'event' in name:
                self.names[name] = run_test.read_text(f'/sys/class/input/{name.split("/")[1]}/device/name').strip()
        self.thread = threading.Thread(target=self.read)
        self.thread.start()

    @staticmethod
    def devices():
        found = {n for n in os.listdir('/dev') if n.startswith('hidraw')}
        if os.path.isdir('/dev/input'):
            found |= {f'input/{n}' for n in os.listdir('/dev/input') if n.startswith('event')}
        return found

    def read(self):
        open_groups = {fd: [] for fd in self.files}
        while not self.stop.is_set():
            for fd in select.select(list(self.files), [], [], 0.2)[0]:
                try:
                    data = os.read(fd, 4096)
                except OSError:
                    self.stop.set()     # the device is gone
                    break
                if 'hidraw' in self.files[fd]:
                    self.raw.append(data.hex())
                    continue
                for _, _, kind, code, value in EVENT.iter_unpack(data):
                    group = open_groups[fd]
                    if kind == EV_KEY and value != 2:       # 2: the kernel's own repeat
                        group.append(('key', code, value == 1))
                    elif kind == EV_REL and code in REL:
                        group.append((REL[code], value))
                    elif kind == EV_SYN and group:
                        self.groups[self.report_of(group)].append(sorted(group))
                        open_groups[fd] = []

    @staticmethod
    def report_of(group):
        """The report ID its device has: keyboard, mouse or consumer keys"""
        if any(e[0] != 'key' or e[1] in BUTTONS.values() for e in group):
            return 2
        return 3 if any(e[1] in CONSUMER.values() for e in group) else 1

    def close(self):
        self.stop.set()
        self.thread.join()
        for fd in self.files:
            os.close(fd)


class Tool:
    """bluetoothctl, as a user would type into it"""

    def __init__(self, log_path):
        self.text, self.log = '', open(log_path, 'w', encoding='utf-8')
        master, slave = pty.openpty()
        self.master = master
        self.proc = subprocess.Popen(['bluetoothctl', '--agent', 'NoInputNoOutput'], stdin=slave, stdout=slave,
                                     stderr=slave, env=dict(os.environ, TERM='dumb'))
        os.close(slave)
        threading.Thread(target=self.pump, daemon=True).start()

    def pump(self):
        while True:
            try:
                data = os.read(self.master, 4096).decode('utf-8', 'replace')
            except OSError:
                return
            self.text += re.sub(r'\x1b\[[0-9;?]*[A-Za-z]|[\r\x01\x02]', '', data)
            self.log.write(data)
            self.log.flush()

    def ask(self, command, answer, timeout=30, failure=None):
        """Types `command`; whether `answer` (a pattern) comes"""
        start = len(self.text)
        os.write(self.master, f'{command}\n'.encode())
        deadline = time.time() + timeout
        while time.time() < deadline:
            if re.search(answer, self.text[start:]):
                return True
            if failure and re.search(failure, self.text[start:]):
                return False
            time.sleep(0.1)
        return False

    def close(self):
        self.proc.kill()
        self.proc.wait()


def virtual():
    return [n for n in controllers() if os.path.realpath(f'{CLASS_DIR}/{n}').startswith(VIRTUAL)]


class Bench:
    def __init__(self, args, case, helper='share'):
        self.args, self.failures, self.notes = args, [], []
        self.out = os.path.join(args.out, case)
        shutil.rmtree(self.out, ignore_errors=True)
        os.makedirs(self.out)
        self.temp = tempfile.mkdtemp(prefix='bluecaster-share-')
        os.chmod(self.temp, 0o755)
        self.core_file = shutil.copy(args.bluecaster, self.temp)
        if helper:
            subprocess.run(['setcap', CAPABILITIES[helper], shutil.copy(args.helper, self.temp)], check=True)
        self.user_dir = os.path.join(self.temp, 'user')
        os.mkdir(self.user_dir)
        os.chown(self.user_dir, NOBODY, NOBODY)
        self.procs, self.core, self.tool, self.adapter, self.peer = [], None, None, None, None
        try:
            self.port = run_test.free_port(args.base_port)
            beside = run_test.free_port(self.port + 60)
            self.procs.append(run_test.start_sink(
                self.port, os.path.join(self.out, 'headset.pklg'), os.path.join(self.out, 'headset.log'),
                extra=['--codecs', 'sbc', '--dual-mode', '--le-link', '--second-port', str(beside)]))
            proc, self.peer = start_peer(run_test, self.out, 'device', self.port, '--transport',
                                         f'tcp-client:127.0.0.1:{beside}')
            self.procs.append(proc)
            self.address = self.peer.do('state')['address']
        except BaseException:
            self.close()
            raise

    def check(self, ok, text):
        if not ok:
            self.failures.append(text)
        return ok

    def log(self):
        return run_test.read_text(os.path.join(self.user_dir, 'bluecaster.log'))

    def start(self, adapter=None, way=None):
        """The core, streaming and sharing. adapter: one of the system's (way: how to reach it); None: the emulator's"""
        config = os.path.join(self.user_dir, 'config')
        os.makedirs(config, exist_ok=True)
        with open(os.path.join(config, 'settings.json'), 'w', encoding='utf-8') as f:
            json.dump({'debug_mode': True, 'dev_features': {'peripherals': True}, 'shared_radio_enabled': True,
                       'shared_radio_adapter': adapter or '1209:0001',
                       'shared_radio_peers': [{'address': self.address, 'name': ''}]}, f)
        subprocess.run(['chown', '-R', f'{NOBODY}:{NOBODY}', config], check=True)
        env = {'PATH': '/usr/bin:/bin', 'HOME': self.user_dir, 'LANG': 'C.UTF-8', 'BLUECASTER_CONFIG_DIR': config,
               'BLUECASTER_LOG': 'debug'}
        command = [self.core_file, '--cli', '-d', HEADSET_ADDRESS, '-c', 'sbc', '--test-tone', '--duration',
                   str(SECONDS)]
        if way:
            command += ['--adapter-way', way]
        if not adapter:
            command += ['--hci-tcp', f'127.0.0.1:{self.port}', '--shared-radio-emu', 'system',
                        '--shared-radio-trace', os.path.join(self.user_dir, 'broker.jsonl')]
        with open(os.path.join(self.user_dir, 'bluecaster.log'), 'w', encoding='utf-8') as log:
            self.core = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                         env=env, cwd=self.user_dir, user=NOBODY, group=NOBODY, extra_groups=[])

    def until(self, true, timeout, what):
        deadline = time.time() + timeout
        while not true():
            if time.time() > deadline or (self.core and self.core.poll() is not None):
                self.failures.append(f'{what}: not within {timeout} s')
                return False
            time.sleep(0.1)
        return True

    def says(self, text, timeout=60):
        return self.until(lambda: TEXT[text] in self.log(), timeout, f'the message "{TEXT[text]}"')

    def streaming(self):
        return self.until(lambda: '[Streaming]' in self.log(), 60, 'the stream')

    def controller(self):
        """The virtual controller's name, once the system has it. With the USB adapter opened directly, that is
        the name the adapter had"""
        return virtual()[0] if self.until(virtual, 60, 'the virtual controller') else None

    def gone(self, name, how):
        began = time.time()
        while virtual() and time.time() < began + 10:
            time.sleep(0.02)
        self.check(not virtual(), f'{how}: {name} is still there')
        self.notes.append(f'{how}: {name} gone after {time.time() - began:.1f} s')

    def stop(self, with_signal=signal.SIGINT):
        self.core.send_signal(with_signal)
        try:
            return self.core.wait(30)
        except subprocess.TimeoutExpired:
            self.failures.append('the core did not stop')
            self.core.kill()
            return self.core.wait()

    def pair(self, name, role='hogp'):
        """The system finds, pairs and connects the keyboard; its input devices"""
        before, address = InputReader.devices(), self.address
        self.peer.do('start_role', role=role)
        self.tool = tool = Tool(os.path.join(self.out, 'bluetoothctl.log'))
        # The service has taken it, and turned it on
        if not self.until(lambda: tool.ask('show', r'Powered: yes', 2), 30, 'a powered controller in bluetoothctl'):
            return None
        # An earlier case's pairing, which this peer knows nothing of
        tool.ask(f'remove {address}', r'has been removed|not available', 10)
        steps = [('scan on', rf'Device {address}', 40, None),
                 (f'pair {address}', r'Pairing successful', 40, r'Failed to pair'),
                 (f'trust {address}', r'trust succeeded', 10, None),
                 (f'connect {address}', r'Connection successful', 40, r'Failed to connect'),
                 ('scan off', r'Discovery stopped', 10, r'Failed to stop')]
        for command, answer, timeout, failure in steps:
            if not self.check(tool.ask(command, answer, timeout, failure), f'bluetoothctl: {command} failed'):
                return None
        self.peer.wait('ready', timeout=30)
        # Keyboard with the volume keys, and mouse
        if not self.until(lambda: len([n for n in InputReader.devices() - before if 'event' in n]) >= 2, 20,
                          'the input devices'):
            return None
        time.sleep(1)
        return before

    def types(self, before):
        """What the peer sends is what the kernel's input devices report"""
        reader = InputReader(before)
        # Only the reports of this
        done = len(self.peer.do('log', dir='sent', kind='input_report')['entries'])
        for action in (dict(do='type', text='Hello, shared radio! 123\n'),
                       dict(do='type', keys=['ctrl+shift+a', 'f5', 'left']),
                       dict(do='mouse_move', dx=120, dy=-45, steps=10),
                       dict(do='mouse_button', button='left'), dict(do='mouse_button', button='right'),
                       dict(do='mouse_wheel', delta=-2), dict(do='consumer', key='volume_up')):
            self.peer.do(action.pop('do'), **action)
        time.sleep(2)
        reader.close()
        sent = [e['hex'].replace(' ', '').lower()
                for e in self.peer.do('log', dir='sent', kind='input_report')['entries']][done:]
        self.check(len(sent) > 60, f'the peer sent only {len(sent)} reports')
        self.check(reader.raw == sent, f'raw reports differ: {len(reader.raw)} arrived, {len(sent)} sent')
        want = expected_events(sent)
        for report, name in ((1, 'keyboard'), (2, 'mouse'), (3, 'consumer keys')):
            got = reader.groups[report]
            at = next((i for i, (g, w) in enumerate(zip(got, want[report])) if g != w), None)
            self.check(got == want[report], f'{name}: {len(got)} groups of events, expected {len(want[report])}; '
                       f'first difference: {at if at is None else (got[at], want[report][at])}')
        self.notes.append(f'{len(sent)} reports sent, {len(reader.raw)} raw reports and '
                          f'{sum(map(len, reader.groups.values()))} groups of events arrived')
        self.notes.append(f'input devices: {sorted(reader.names.values())}')

    def audio(self):
        """The headset got the test tone, all the time"""
        text = subprocess.run([self.args.decoder, os.path.join(self.out, 'headset.pklg'), '-o',
                               os.path.join(self.out, 'heard'), '--received'], capture_output=True, text=True,
                              encoding='utf-8', errors='replace').stdout
        r = run_test.parse_report(text)
        self.notes += [f'headset: {line}' for line in text.splitlines() if line.startswith('RESULT')]
        self.check(r['streams'] == 1 and r['result_ok'], f'headset: {r["streams"]} streams, {r["problems"]}')
        ok, notes = run_test.tone_check(r['wav']) if r['wav'] else (False, 'no decoded WAV')
        self.check(ok, f'test tone not found: {notes}')
        self.notes.append(f'{notes}; {r["audio_s"]} s of audio')

    def commands(self):
        """What the system asked of the virtual controller, and what it does not know"""
        path = os.path.join(self.user_dir, 'broker.jsonl')
        asked, answered, unknown = Counter(), Counter(), set()
        for line in run_test.read_text(path).splitlines():
            entry = json.loads(line)
            if entry['from'] == 'windows' and entry.get('kind') == 'command':
                asked[entry['opcode']] += 1
            for o in entry['out']:
                if o['to'] == 'windows' and o.get('event') in ('0x0e', '0x0f'):
                    answered[o['opcode']] += 1
                    unknown |= {o['opcode']} if o.get('status') == '0x01' else set()
        self.check(not asked - answered, f'commands without an answer: {dict(asked - answered)}')
        self.notes.append(f'{len(asked)} different commands, unknown to the virtual controller: '
                          f'{sorted(unknown) or "none"}')

    def close(self):
        if self.tool:
            self.tool.close()
        if self.core and self.core.poll() is None:
            self.core.kill()
            self.core.wait()
        if self.peer:
            self.peer.close()
        if self.adapter:
            self.adapter.unplug()
        for p in self.procs:
            p.terminate()
            p.wait(10)
        for f in os.listdir(self.user_dir):
            if f.endswith(('.log', '.jsonl')):
                shutil.copy(os.path.join(self.user_dir, f), self.out)
        self.check('panicked at' not in self.log(), 'BlueCaster panicked')
        shutil.rmtree(self.temp, ignore_errors=True)


def typing(b):
    """The whole way: keyboard, BlueCaster's broker, the kernel, BlueZ, the kernel's input devices"""
    b.start()
    name = b.controller()
    if name and b.streaming():
        paired = b.pair(name)
        if paired is not None:
            b.types(paired)
            b.check('[Streaming]' in b.log() and b.core.poll() is None, 'the stream ended')
        rc = b.stop()
        b.notes.append(f'the core stopped with {rc}')
        b.gone(name, 'stopped')
        b.commands()
        b.audio()


def classic(b):
    """The same with a classic keyboard and mouse"""
    b.start()
    name = b.controller()
    if name and b.streaming():
        paired = b.pair(name, 'hid')
        if paired is not None:
            b.types(paired)
        b.stop()
        b.commands()
        b.audio()


def reconnect(b):
    """The LE keyboard is switched off and on again: BlueZ connects it by itself, and it types"""
    b.start()
    name = b.controller()
    if name and b.streaming():
        before = b.pair(name)
        if before is not None:
            seen = len([e for e in b.peer.do('log')['entries'] if e['kind'] == 'ready'])
            b.peer.do('drop')
            if b.until(lambda: len([e for e in b.peer.do('log')['entries'] if e['kind'] == 'ready']) > seen, 40,
                       'the keyboard is back'):
                time.sleep(3)
                b.types(before)
        b.stop()
        b.commands()
        b.audio()


def killed(b):
    """The core dies: the system's controller goes with it"""
    b.start()
    name = b.controller()
    if name and b.streaming():
        b.stop(signal.SIGKILL)
        b.gone(name, 'killed')


def no_service(b):
    """BlueZ does not run: the audio goes on, and the message goes away once BlueZ is there"""
    b.start()
    if b.controller() and b.streaming() and b.says('service'):
        b.commands()
        with Service(b.out):
            b.until(lambda: 'Linux uses the virtual controller now' in b.log(), 20, 'the service took it')
        b.check(b.core.poll() is None, 'the stream ended')


def no_node(b):
    os.rename(NODE, f'{NODE}.away')
    try:
        b.start()
        b.says('node')
    finally:
        os.rename(f'{NODE}.away', NODE)


def refused(text):
    def case(b):
        """Without the right to it, the audio goes on"""
        b.start()
        if b.says(text) and b.streaming():
            b.check(not virtual(), 'a controller came')
    return case


def usb_node(name):
    """The device file of a controller's USB adapter"""
    device = os.path.dirname(os.path.realpath(f'{CLASS_DIR}/{name}/device'))
    return '/dev/bus/usb/{:03}/{:03}'.format(*(int(run_test.read_text(f'{device}/{n}')) for n in ('busnum', 'devnum')))


def plugged_in(b, way):
    """The adapter is one the system runs: it goes to BlueCaster, and the virtual one comes"""
    b.adapter = UsbAdapter(b.port)
    time.sleep(3)
    b.notes.append(f'the adapter is {b.adapter.name}')
    if way == 'direct':
        os.chmod(usb_node(b.adapter.name), 0o666)      # as packaging/linux/60-bluecaster.rules
    b.start('1209:0001', way)
    name = b.controller()
    if name and b.streaming():
        through = f"through the system's driver, as {b.adapter.name}" in b.log()
        b.check(through == (way == 'system'), f'through the driver: {through}')
        paired = b.pair(name)
        if paired is not None:
            b.types(paired)
        b.stop()
        b.gone(name, 'stopped')
        b.audio()


class Service:
    """The system's Bluetooth service"""

    def __init__(self, out):
        program = next(p for p in BLUETOOTHD if os.path.exists(p))
        self.log = open(os.path.join(out, 'bluetoothd.log'), 'w', encoding='utf-8')
        self.proc = subprocess.Popen([program, '-n', '-d'], stdout=self.log, stderr=subprocess.STDOUT)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.proc.terminate()
        self.proc.wait(10)
        self.log.close()


# case: (what it does, the helper's rights, whether BlueZ runs)
CASES = {
    'typing': (typing, 'share', True),
    'system': (lambda b: plugged_in(b, 'system'), 'share', True),
    'direct': (lambda b: plugged_in(b, 'direct'), 'share', True),
    'classic': (classic, 'share', True),
    'reconnect': (reconnect, 'share', True),
    'killed': (killed, 'share', True),
    'no-service': (no_service, 'share', False),
    'no-node': (no_node, 'share', False),
    'no-permission': (refused('permission'), 'plain', False),
    'no-helper': (refused('helper'), None, False),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('cases', nargs='*', help=f'of: {", ".join(CASES)} (default: all)')
    target = os.environ.get('CARGO_TARGET_DIR') or os.path.join(run_test.HERE, '..', '..', 'target')
    parser.add_argument('--bluecaster', default=os.path.join(target, 'debug', 'bluecaster-core'))
    parser.add_argument('--helper', default=os.path.join(target, 'debug', 'bluecaster-hci-open'))
    parser.add_argument('--build-dir', default=os.path.join(run_test.HERE, '..', '..', 'build'))
    parser.add_argument('--decoder', help='as run_test.py')
    parser.add_argument('--out', default=os.path.join(run_test.HERE, 'out', 'share-linux'))
    parser.add_argument('--base-port', type=int, default=9700)
    args = parser.parse_args()
    if os.geteuid() != 0:
        sys.exit('share_linux_test.py needs root')
    unknown = [c for c in args.cases if c not in CASES]
    if unknown:
        sys.exit(f'no such case: {", ".join(unknown)}')
    args.decoder = args.decoder or os.path.join(args.build_dir, 'a2dp_decode', 'bluecaster_decode')
    for f in (args.bluecaster, args.helper, args.decoder):
        if not os.path.isfile(f):
            sys.exit(f'{f} is missing')
    for module in ('hci_vhci', 'uhid', 'hid_generic', 'hidp', 'btusb', 'vhci_hcd'):
        r = subprocess.run(['modprobe', module], capture_output=True, text=True)
        if r.returncode:
            print(f'{module}: {r.stderr.strip()}')
    os.makedirs('/run/dbus', exist_ok=True)
    bus = subprocess.Popen(['dbus-daemon', '--system', '--nofork', '--nopidfile'])
    failed = []
    try:
        for case in args.cases or CASES:
            what, helper, service = CASES[case]
            began, b = time.time(), None
            try:
                b = Bench(args, case, helper)
                if service:
                    with Service(b.out):
                        what(b)
                else:
                    what(b)
            except Exception as e:
                traceback.print_exc()
                if b:
                    b.failures.append(f'{type(e).__name__}: {e}')
            if b:
                b.close()
            ok = b is not None and not b.failures
            print(f'{"PASS" if ok else "FAIL"}  {case}  ({time.time() - began:.0f} s)', flush=True)
            for line in (b.failures + b.notes) if b else []:
                print(f'      {line}', flush=True)
            if not ok:
                failed.append(case)
    finally:
        bus.terminate()
        bus.wait(10)
    print(f'{len(args.cases or CASES) - len(failed)} passed, {len(failed)} failed')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
