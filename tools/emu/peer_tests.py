"""run_test.py --peer: the debug peer (docs/debug-peer.md) against BlueCaster, and
two debug peers against each other.

  - peer-unit: its parts that need no Bluetooth (peer/unit_tests.py)
  - peer-push: two debug peers on one virtual link: one sends files with
    Object Push, the other receives them, with the same size and SHA-256; a
    name twice, a name with a path, a file over the size limit and an aborted
    one (peer/scenarios/push.json). Needs no bluecaster-core
  - peer-typing: the classic keyboard and mouse types, clicks, moves, scrolls
    and is switched off with a key held (typing.json). BlueCaster's input
    helper records what it would pass to Windows, and the record has to be
    exactly what the reports the peer sent stand for. Debug builds only
  - peer-typing-le: the same over Bluetooth LE (typing-le.json)
  - peer-lights: the keyboard lights arrive, and BlueCaster counts every
    report and event of the input after them (lights.json); any build
  - peer-dry-run: a core whose settings turn keyboards and mice on (not
    --hid-test) only counts their input when its adapter is the emulator.
    Sends no input, so a failure cannot type into the PC
  - share-typing: "Share with Windows". An LE keyboard and mouse reaches a
    stand-in for Windows through BlueCaster's broker and virtual controller,
    with every report as it was sent (share-typing.json)
  - share-reconnect: a mouse with a random static address is switched off,
    and connects again through the accept list with the keys of its pairing
  - share-private: the same with a device that has another private address each
    time. The stand-in gives the virtual controller its key, and gets it by its
    identity from then on
  - share-audio: share-typing while BlueCaster streams to a headset
  - share-classic-keyboard: the stand-in finds the classic keyboard and mouse
    with an inquiry, pairs and connects; every report arrives as it was sent
  - share-classic-push: the stand-in sends files to a classic device. They
    arrive whole and in reasonable time, and Windows never has more packets
    in the adapter than its share of the buffers
  - share-classic-audio: a file and the classic keyboard while BlueCaster
    streams to a headset. Windows' connection to the headset is refused
  - share-incoming: a classic device that connects by itself. BlueCaster gets
    it while nobody knows it; once paired with the stand-in, the stand-in
    does, and its reports arrive
  - share-incoming-push: the device finds the PC, with BlueCaster's name and
    the services of both, and sends a file to the stand-in
  - share-incoming-audio: both while BlueCaster streams to a headset
  - share-incoming-headset: BlueCaster's headset connects by itself, and plays,
    while the stand-in takes connections and can be found
  - share-unlisted: an LE device that is not listed: the stand-in neither finds
    nor connects to it
  - share-discover: nothing listed, and Windows may see all peripherals: the
    stand-in finds that device, pairs and connects it again
  - share-discover-audio: the same beside a stream to a headset, after 200
    devices that advertise as fast as they can. The stand-in gets some of the
    reports only, and the audio goes on
  - share-gaps: the virtual controller answers every command, also those it
    does not support
    The share cases need a debug build (--shared-radio-emu)
Outputs go to tools/emu/out/<case>/.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import threading

from peer import keys, scenario
from peer.client import PeerClient, PeerError
from rust_controllers import RustControllers

HERE = os.path.dirname(os.path.abspath(__file__))
SCENARIOS = os.path.join(HERE, 'peer', 'scenarios')
PEER_ADDRESS = '00:A2:D0:00:00:20'
BLUECASTER_ADDRESS = '00:A2:D0:00:00:01'
HID_LEDS = 5
RECORD_FILE = '<record-file>'
# case: (scenario, seconds the core runs, its options); None: no core
CASES = {
    'peer-unit': None,
    'peer-push': None,
    'peer-typing': ('typing', 14, ['--hid-device', PEER_ADDRESS, '--hid-helper-record',
                                   '--hid-helper-record-file', RECORD_FILE]),
    'peer-typing-le': ('typing-le', 16, ['--hid-le-device', PEER_ADDRESS, '--hid-helper-record',
                                         '--hid-helper-record-file', RECORD_FILE]),
    'peer-lights': ('lights', 12, ['--hid-device', PEER_ADDRESS, '--hid-leds', str(HID_LEDS)]),
    'peer-dry-run': (None, 0, []),
    'share-typing': (None, 0, ['--shared-radio-emu']),
    'share-reconnect': (None, 0, ['--shared-radio-emu']),
    'share-private': (None, 0, ['--shared-radio-emu']),
    'share-audio': (None, 0, ['--shared-radio-emu']),
    'share-classic-keyboard': (None, 0, ['--shared-radio-emu']),
    'share-classic-push': (None, 0, ['--shared-radio-emu']),
    'share-classic-audio': (None, 0, ['--shared-radio-emu']),
    'share-incoming': (None, 0, ['--shared-radio-emu']),
    'share-incoming-push': (None, 0, ['--shared-radio-emu']),
    'share-incoming-audio': (None, 0, ['--shared-radio-emu']),
    'share-incoming-headset': (None, 0, ['--shared-radio-emu']),
    'share-unlisted': (None, 0, ['--shared-radio-emu']),
    'share-discover': (None, 0, ['--shared-radio-emu']),
    'share-discover-audio': (None, 0, ['--shared-radio-emu']),
    'share-gaps': (None, 0, ['--shared-radio-emu']),
}
# case: (scenario, beside a stream to a headset)
SHARE_CASES = {
    'share-typing': ('share-typing', False),
    'share-reconnect': ('share-reconnect', False),
    'share-private': ('share-private', False),
    'share-audio': ('share-typing', True),
    'share-classic-keyboard': ('share-classic-keyboard', False),
    'share-classic-push': ('share-classic-push', False),
    'share-classic-audio': ('share-classic-audio', True),
    'share-incoming': ('share-incoming', False),
    'share-incoming-push': ('share-incoming-push', False),
    'share-incoming-audio': ('share-incoming-audio', True),
    'share-incoming-headset': ('share-incoming-headset', True),
    'share-unlisted': ('share-unlisted', False),
    'share-discover': ('share-discover', False),
    'share-discover-audio': ('share-discover-audio', True),
    'share-gaps': ('share-gaps', False),
}
# More options of the headset and of BlueCaster: here the headset connects by
# itself, once the stand-in can be found
SHARE_OPTIONS = {'share-incoming-headset': (['--pages-first', '12'], ['--listen-idle'])}
# Those in which the classic device pairs with the stand-in: BlueCaster
# remembers that it is Windows'
SHARE_PAIRS = ('share-incoming', 'share-incoming-push', 'share-incoming-audio')
# Those that also run on the controllers of bluecaster-emu (--rust-controller)
RUST_CONTROLLER_CASES = ['peer-typing-le', 'share-typing', 'share-reconnect', 'share-audio']
SHARE_SECONDS = 180     # at most: the core is stopped once the scenario ended
HEADSET_ADDRESS = '00:A2:D0:00:00:02'
STATIC_ADDRESS = 'F0:A2:D0:00:00:21'
# Of the emulated adapter's 8 buffers (broker/credits.rs)
WINDOWS_SHARE = 2
# Of LE devices that are not listed: 50 (broker/nearby.rs), and once as many
# more at the start
REPORTS_PER_SECOND = 100
PUSH_BYTES_PER_SECOND = 30_000
MAX_AUDIO_GAP_MS = 1000
NO_RECORD = 'is a test switch of debug builds'
NO_SHARE = '--shared-radio-emu needs a debug build'
# A report that releases everything, per report ID
RELEASED = ['01' + '00' * 8, '02' + '00' * 6, '0300']


def start_peer(rt, out, name, port, *extra):
    """A debug_peer.py process and a client of it"""
    log = os.path.join(out, f'{name}.log')
    proc = rt.start_sink(port, os.path.join(out, f'{name}.pklg'), log, script='debug_peer.py',
                         extra=['--control-port', '0', '--files', os.path.join(out, f'{name}-files'), *extra])
    host, _, control = re.search(r'control=(\S+)', proc.ready_line).group(1).rpartition(':')
    try:
        return proc, PeerClient(host, int(control))
    except BaseException:
        proc.kill()
        raise


def start_controllers(args, out, port, *others):
    """bluecaster-emu with the controller for BlueCaster on `port` and one for
    the debug peer, then the others"""
    return RustControllers(args.rust_controller, [(port, BLUECASTER_ADDRESS, None, '--le'),
                                                  (0, PEER_ADDRESS, None, '--le'), *others],
                           os.path.join(out, 'controllers.log'))


def start_device(rt, args, out, name, port):
    """A debug peer, and the controller for BlueCaster on `port`: the process,
    its client and the Rust controllers, if they are used"""
    if not args.rust_controller:
        return *start_peer(rt, out, name, port), None
    controllers = start_controllers(args, out, port)
    try:
        proc, client = start_peer(rt, out, name, port, '--transport', f'tcp-client:127.0.0.1:{controllers.ports[1]}')
    except BaseException:
        controllers.stop()
        raise
    return proc, client, controllers


def run_unit(rt, args, out, port):
    r = subprocess.run([sys.executable, '-m', 'unittest', 'peer.unit_tests'], cwd=HERE, capture_output=True, text=True,
                       encoding='utf-8', errors='replace', env=dict(os.environ, PYTHONUTF8='1'))
    with open(os.path.join(out, 'unit.log'), 'w', encoding='utf-8') as f:
        f.write(r.stdout + r.stderr)
    count = re.search(r'Ran (\d+) tests', r.stderr)
    return [] if r.returncode == 0 else ['see unit.log'], f'{count.group(1) if count else "no"} tests'


def run_push(rt, args, out, port):
    procs = []
    try:
        receiver, a = start_peer(rt, out, 'receiver', port)
        procs.append(receiver)
        # The second peer is the other end of the first one's link
        sender, b = start_peer(rt, out, 'sender', port, '--transport', f'tcp-client:127.0.0.1:{port}')
        procs.append(sender)
        failures = []
        with a, b, open(os.path.join(out, 'scenario.log'), 'w', encoding='utf-8') as log:
            try:
                scenario.run(scenario.load(os.path.join(SCENARIOS, 'push.json')), {'receiver': a, 'sender': b},
                             lambda line: print(line, file=log))
            except scenario.ScenarioError as e:
                failures.append(str(e))
            files = a.do('files')['files']
        folder = os.path.join(out, 'receiver-files', 'received')
        left = sorted(os.listdir(folder)) if os.path.isdir(folder) else []
        if left != sorted(f['name'] for f in files):
            failures.append(f'the directory has {left}')
        if sorted(os.listdir(os.path.join(out, 'receiver-files'))) != ['received']:
            failures.append('a file was written outside the directory')
        return failures, f'{len(files)} files, {sum(f["size"] for f in files)} bytes received'
    finally:
        for p in procs:
            p.terminate()
            p.wait(10)


def run_dry_run(rt, args, out, port):
    config = os.path.join(out, 'config')
    os.makedirs(os.path.join(config, 'devices'))
    with open(os.path.join(config, 'settings.json'), 'w', encoding='utf-8') as f:
        json.dump({'debug_mode': True, 'hid_host': True}, f)
    with open(os.path.join(config, 'devices', 'hid_devices.txt'), 'w', encoding='utf-8', newline='\n') as f:
        f.write(f'{PEER_ADDRESS}|Debug peer\n')
    proc, client = start_peer(rt, out, 'peer', port)
    try:
        client.close()
        rc, text = rt.run_cli([args.bluecaster, '--cli', '--hci-tcp', f'127.0.0.1:{port}', '--scan', '3'],
                              dict(os.environ, BLUECASTER_CONFIG_DIR=config, BLUECASTER_LOG='debug'), 60)
    finally:
        proc.terminate()
        proc.wait(10)
    with open(os.path.join(out, 'bluecaster.log'), 'w', encoding='utf-8') as f:
        f.write(text)
    line = re.search(r'HID host is on .*their input (.*)', text)
    failures = [] if rc == 0 else [f'BlueCaster exited with {rc} (see bluecaster.log)']
    if line is None:
        failures.append('keyboards and mice were not turned on by the settings (see bluecaster.log)')
    elif line.group(1).strip() != 'is only counted':
        failures.append(f"the emulated device's input {line.group(1).strip()}")
    return failures, f'input {line.group(1).strip()}' if line else 'no HID host'


def check_pushes(files):
    """Files the stand-in sent: at no less than a slow classic link's speed"""
    slow = [f for f in files if f['seconds'] > 5 + f['size'] / PUSH_BYTES_PER_SECOND]
    return [f'{f["size"]} bytes took {f["seconds"]} s' for f in slow]


def most_at_adapter(entries):
    """The most data packets of Windows' that were in the adapter at a time"""
    at_adapter, most = {}, 0
    for e in entries:
        for handle, count in e.get('completed', []):
            if handle in at_adapter:
                at_adapter[handle] -= count
        if e.get('event') == '0x05':
            at_adapter.pop(e.get('handle'), None)
        if e['from'] == 'bluecaster':
            continue
        for out in e['out']:
            if out['to'] == 'controller' and out['kind'] == 'acl':
                at_adapter[out['handle']] = at_adapter.get(out['handle'], 0) + 1
                most = max(most, sum(at_adapter.values()))
    return most


def busiest_seconds(entries):
    """The most LE advertisements the adapter reported in a second, and the most the stand-in got"""
    heard = [e['ms'] for e in entries if e['from'] == 'controller' and e.get('subevent') in ('0x02', '0x0d')]
    told = [e['ms'] for e in entries for out in e['out'] if out['to'] == 'windows scan']

    def most(times):
        first, best = 0, 0
        for i, t in enumerate(times):
            while t - times[first] >= 1000:
                first += 1
            best = max(best, i - first + 1)
        return best
    return most(heard), most(told)


def shared_peers(case, clients):
    """The LE devices listed for Windows"""
    if case.startswith('share-discover'):
        return []
    if case.startswith('share-incoming') or case == 'share-unlisted':
        return [STATIC_ADDRESS]
    device = clients['device'].do('state')
    if case == 'share-private':
        return [device['private_address']]
    return [device['address'], STATIC_ADDRESS]


def run_share(rt, args, case, out, port):
    """device <-> emulated controller <-> bluecaster-core <-> virtual controller <-> stand-in for Windows"""
    name, audio = SHARE_CASES[case]
    config, trace = os.path.join(out, 'config'), os.path.join(out, 'broker.jsonl')
    env = dict(os.environ, BLUECASTER_CONFIG_DIR=config, BLUECASTER_LOG='debug')
    tap = rt.free_port(port + 40)
    log_path = os.path.join(out, 'bluecaster.log')
    procs, clients, failures, detail, core, controllers = [], {}, [], 'no reports', None, None
    of_headset, of_core = SHARE_OPTIONS.get(case, ([], []))
    try:
        if audio:
            if args.rust_controller:
                controllers = start_controllers(args, out, port, (0, HEADSET_ADDRESS, None))
                beside, headset = controllers.ports[1:]
                options = ['--rust-controller', str(headset), '--rust-control', str(controllers.control)]
            else:
                beside = rt.free_port(port + 60)
                options = ['--dual-mode', '--le-link', '--second-port', str(beside)]
            procs.append(rt.start_sink(port, os.path.join(out, 'headset.pklg'), os.path.join(out, 'headset.log'),
                                       extra=['--codecs', 'sbc', *options, *of_headset]))
            proc, clients['device'] = start_peer(rt, out, 'device', port, '--transport', f'tcp-client:127.0.0.1:{beside}')
            job = ['-d', HEADSET_ADDRESS, '-c', 'sbc', '--test-tone', '--duration', str(SHARE_SECONDS), *of_core]
        else:
            proc, clients['device'], controllers = start_device(rt, args, out, 'device', port)
            job = ['--scan', str(SHARE_SECONDS)]
        procs.append(proc)
        devices = os.path.join(config, 'devices')
        os.makedirs(devices)
        with open(os.path.join(devices, 'devices.txt'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(f'{HEADSET_ADDRESS}|Headset\n')
        with open(os.path.join(config, 'settings.json'), 'w', encoding='utf-8') as f:
            json.dump({'debug_mode': True, 'dev_features': {'peripherals': True}, 'shared_radio_enabled': True,
                       'shared_radio_adapter': '1209:0001',     # never opened
                       'shared_radio_all': case.startswith('share-discover'),
                       'shared_radio_peers': [{'address': a, 'name': ''} for a in shared_peers(case, clients)]}, f)

        with open(log_path, 'w', encoding='utf-8') as log:
            core = subprocess.Popen(
                [args.bluecaster, '--cli', '--hci-tcp', f'127.0.0.1:{port}', '--shared-radio-emu', str(tap),
                 '--shared-radio-trace', trace] + job, stdout=log, stderr=subprocess.STDOUT, env=env)
        try:
            proc, clients['windows'] = start_peer(rt, out, 'windows', port, '--transport', f'usbip:127.0.0.1:{tap}',
                                                  '--broker-trace', trace)
            procs.append(proc)
            if audio:
                started = clients['windows'].do('broker', count_only=True)['last_seq']
            with open(os.path.join(out, 'scenario.log'), 'w', encoding='utf-8') as log:
                scenario.run(scenario.load(os.path.join(SCENARIOS, f'{name}.json')), clients,
                             lambda line: print(line, file=log))
            sent = [e['hex'] for e in clients['device'].do('log', dir='sent', kind='input_report')['entries']]
            got = [e['hex'] for e in clients['windows'].do('log', kind='input_report')['entries']]
            counts = clients['windows'].do('broker', count_only=True)
            detail = f'{len(sent)} reports, {len(got)} arrived, {counts["packets"]} packets traced'
            if got != sent:
                at = next((i for i, (g, w) in enumerate(zip(got, sent)) if g != w), min(len(got), len(sent)))
                failures.append(f'report {at + 1} on: {got[at:at + 3]}, sent {sent[at:at + 3]}')
            if clients['device'].do('log', kind='crowd_done')['entries']:
                entries = clients['windows'].do('broker')['entries']
                heard, told = busiest_seconds(entries)
                detail += f', up to {heard} advertisements a second, {told} for the stand-in'
                if heard < 2 * REPORTS_PER_SECOND or not 10 <= told <= REPORTS_PER_SECOND:
                    failures.append(f'{told} of {heard} advertisements a second went to the stand-in')
            if case in SHARE_PAIRS:
                remembered = rt.read_text(os.path.join(devices, 'shared_radio_paired.txt')).split()
                if remembered != [clients['device'].do('state')['address']]:
                    failures.append(f'remembered as paired with Windows: {remembered}')
            files = clients['windows'].do('log', kind='file_sent')['entries']
            failures += check_pushes(files)
            if files:
                most = most_at_adapter(clients['windows'].do('broker')['entries'])
                detail += f', files in {" + ".join(str(f["seconds"]) for f in files)} s, {most} packets at a time'
                if not 1 <= most <= WINDOWS_SHARE:
                    failures.append(f'{most} data packets of Windows in the adapter, its share is {WINDOWS_SHARE}')
            if audio:
                entries = clients['windows'].do('broker', since=started, source='bluecaster')['entries']
                media = [e['ms'] for e in entries if e['kind'] == 'acl' and e['length'] > 300]
                gap = max((b - a for a, b in zip(media, media[1:])), default=0)
                detail += f', {len(media)} audio packets meanwhile, at most {gap} ms apart'
                if len(media) < 100:
                    failures.append(f'only {len(media)} audio packets went out meanwhile')
                if gap > MAX_AUDIO_GAP_MS:
                    failures.append(f'no audio packet went out for {gap} ms')
        except (scenario.ScenarioError, PeerError, RuntimeError, OSError) as e:
            failures.append(str(e))
        if core.poll() is not None:
            failures.append(f'BlueCaster exited with {core.returncode} (see bluecaster.log)')
    finally:
        for client in clients.values():
            client.close()
        if core:
            core.kill()     # off Windows, a running --scan would outlast terminate()
            core.wait(10)
        for p in procs:
            p.terminate()
            p.wait(10)
        if controllers:
            controllers.stop()
    text = rt.read_text(log_path) if core else ''
    if NO_SHARE in text:
        return ['needs a debug build of bluecaster-core (--bluecaster)'], 'release build'
    if 'panicked at' in text:
        failures.append('BlueCaster panicked (see bluecaster.log)')
    if audio:
        states = re.findall(r'^\[(\w+)\]', text, re.M)
        if states.count('Streaming') != 1 or states[-1] != 'Streaming':
            failures.append(f'the stream did not run through: {states}')
    return failures, detail


def check_input(rt, text, sent, record_file):
    """Compares what BlueCaster made of the reports with the reports"""
    failures = []
    final = next((rt.parse_hid_line(line) for line in text.splitlines() if line.startswith('hid final:')), None)
    if final is None:
        return ['no "hid final:" line (see bluecaster.log)'], 'no counts'
    released = record_file is not None      # those scenarios end with a key held and the link dropped
    expected = keys.expected_record(sent + (RELEASED if released else []))
    for key, value in (('reports', len(sent)), ('events', len(expected)), ('undecoded', 0), ('blocked', 0)):
        if final.get(key) != value:
            failures.append(f'{key}={final.get(key)}, expected {value}')
    if record_file is not None:
        recorded = [line for line in rt.read_text(record_file).splitlines() if not line.startswith('exit')]
        got, want = keys.merge_moves(recorded), keys.merge_moves(expected)
        if got != want:
            at = next((i for i, (g, w) in enumerate(zip(got, want)) if g != w), min(len(got), len(want)))
            failures.append(f'the record differs from input {at + 1} on: {got[at:at + 3]}, expected {want[at:at + 3]}')
    return failures, f'{len(sent)} reports, {len(expected)} inputs' + (' recorded as sent' if record_file else '')


def run_core_case(rt, args, case, out, port):
    name, seconds, options = CASES[case]
    record_file = os.path.join(out, 'record.txt') if RECORD_FILE in options else None
    options = [record_file if o == RECORD_FILE else o for o in options]
    proc, client, controllers = start_device(rt, args, out, 'peer', port)
    result = {}

    def core():
        result['rc'], result['text'] = rt.run_cli(
            [args.bluecaster, '--cli', '--hci-tcp', f'127.0.0.1:{port}', '--hci-capture-keep', 'audio',
             '--hci-capture', os.path.join(out, 'bluecaster.pklg'), '--hid-test', str(seconds)] + options,
            dict(os.environ, BLUECASTER_CONFIG_DIR=os.path.join(out, 'config'), BLUECASTER_LOG='debug'), seconds + 60)
        if result['rc'] != 0:
            client.close()    # nothing more will come: the scenario need not wait for it

    failures, sent = [], []
    try:
        thread = threading.Thread(target=core)
        thread.start()
        try:
            with open(os.path.join(out, 'scenario.log'), 'w', encoding='utf-8') as log:
                scenario.run(scenario.load(os.path.join(SCENARIOS, f'{name}.json')), {'peer': client},
                             lambda line: print(line, file=log))
            sent = [e['hex'] for e in client.do('log', dir='sent', kind='input_report')['entries']]
        except (scenario.ScenarioError, PeerError, OSError) as e:
            failures.append(str(e))
        thread.join()
    finally:
        client.close()
        proc.terminate()
        proc.wait(10)
        if controllers:
            controllers.stop()
    text = result['text']
    with open(os.path.join(out, 'bluecaster.log'), 'w', encoding='utf-8') as f:
        f.write(text)
    if NO_RECORD in text:
        return ['--hid-helper-record needs a debug build of bluecaster-core (--bluecaster)'], 'release build'
    if result['rc'] != 0:
        failures.append(f'BlueCaster exited with {result["rc"]} (see bluecaster.log)')
    if failures:
        return failures, f'{len(sent)} reports sent'
    return check_input(rt, text, sent, record_file)


def main(rt, args):
    wanted = args.peer or list(CASES)
    unknown = [c for c in wanted if c not in CASES]
    if unknown:
        sys.exit(f'Unknown debug peer case(s) {unknown}; known: {list(CASES)}')

    def one(index, case):
        print(f'--- {case} ...', flush=True)
        if CASES[case] is not None and not os.path.exists(args.bluecaster):
            if args.peer:
                return report(case, [f'no bluecaster-core at {args.bluecaster} (--bluecaster)'], 'not run')
            print('    SKIP  needs bluecaster-core (--bluecaster)')
            return None
        out = os.path.join(args.out, case)
        shutil.rmtree(out, ignore_errors=True)
        os.makedirs(out)
        port = rt.free_port(args.base_port + 800 + 2 * index)
        run = {'peer-unit': run_unit, 'peer-push': run_push, 'peer-dry-run': run_dry_run}.get(case)
        if run:
            failures, detail = run(rt, args, out, port)
        else:
            start = run_share if case in SHARE_CASES else run_core_case
            failures, detail = start(rt, args, case, out, port)
        # As the *-helper cases of --hid: a release build has no record
        if detail == 'release build' and not args.peer:
            print('    SKIP  needs a debug build of bluecaster-core')
            return None
        return report(case, failures, detail)

    def report(case, failures, detail):
        rt.print_result(failures, detail)
        return case, failures

    body = rt.skip_windows_only(one, lambda c: CASES[c][2] if CASES[c] else [])
    rt.finish(rt.run_cases(args, wanted, body, jobs=1), 'debug peer cases', args)
