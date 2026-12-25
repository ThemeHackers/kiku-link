"""BlueCaster's own Bluetooth stack against the virtual sink - no Bluetooth hardware.

    cargo build -p bt-stack-host --example host_smoke
    python tools/emu/stack_smoke.py --decoder PATH [--example PATH] [case ...]

For each case: starts emu_sink.py (Bumble virtual link + A2DP sink) with the
case's options, runs the example host_smoke, which streams a test tone as SBC
through bt_api::Host the way the core does, and checks both HCI captures with
bluecaster_decode:
  - as many SBC streams as rounds on either side, and no problem found
  - the sink received every packet and frame that was sent, and most of the
    duration
  - decoded audio is identical on both sides and is the test tone

Outputs (captures, logs, reports, WAV) go to tools/emu/out/stack-<case>/, or
to --out. Exit code 0 when every case passed. Uses only the Python standard
library; the sink runs with --python, or the tools/emu/.venv environment.
"""

import argparse
import os
import re
import subprocess
import sys
import time

import run_test as rt
from rust_controllers import RustControllers

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
PC_ADDRESS = '00:A2:D0:00:00:01'
SINK_ADDRESS = '00:A2:D0:00:00:02'
READY_TIMEOUT_S = 20

# Options of emu_sink.py, and how often the example connects and streams
CASES = {
    'plain': ([], 1),
    'seps18': (['--extra-seps', '8'], 1),
    'ssp': (['--ssp-host', '--l2cap-after-encryption'], 1),
    'stray-reject': (['--stray-reject'], 1),
    'delay-report': (['--delay-report', '150'], 1),
    'opens-during-sdp': (['--opens-a2dp-during-sdp', '0.001'], 1),
    'link-key': (['--check-link-key'], 1),
    'crossed': (['--crossed-page'], 1),
    'reconnect': (['--ssp-host', '--l2cap-after-encryption'], 2),
    'unconfigured': (['--leave-channel-unconfigured'], 1),
    # The sink keeps keys of LE pairings only, so it refuses the first round's
    # key in the second: it has to be dropped, and paired again
    'stale-key': (['--check-link-key'], 2),
}
# A line the example's log must have, and how often
EXPECTED_LINES = {
    'stale-key': ('authentication failed, dropping the stored link key', 1),
    # Its second round goes by the key of the first
    'reconnect': ('authentication failed', 0),
}


def exe(name):
    """A program's file name on this system"""
    return name + '.exe' if os.name == 'nt' else name


def venv_python(folder):
    """The interpreter of a virtual environment on this system"""
    return os.path.join(folder, 'Scripts', 'python.exe') if os.name == 'nt' else os.path.join(folder, 'bin', 'python')


def read(path):
    with open(path, encoding='utf-8', errors='replace') as f:
        return f.read()


def decode(args, out, side, capture, extra):
    """bluecaster_decode's report on one capture"""
    text = subprocess.run([args.decoder, capture, '-o', os.path.join(out, side)] + extra, capture_output=True,
                          encoding='utf-8', errors='replace').stdout
    with open(os.path.join(out, f'{side}_report.txt'), 'w', encoding='utf-8', newline='\n') as f:
        f.write(text)
    return rt.parse_report(text)


def stream(args, out, options, rounds, port, captures):
    """Runs the sink and the example; why it failed, or nothing"""
    env = dict(os.environ, PYTHONIOENCODING='utf-8', PYTHONUTF8='1', PYTHONDONTWRITEBYTECODE='1', NO_COLOR='1')
    sink_log = os.path.join(out, 'sink.log')
    controllers = None
    if args.rust_controller:
        controllers = RustControllers(args.rust_controller, [(port, PC_ADDRESS, None), (0, SINK_ADDRESS, None)],
                                      os.path.join(out, 'controllers.log'))
        options = options + ['--rust-controller', str(controllers.ports[1]),
                             '--rust-control', str(controllers.control)]
    with open(sink_log, 'w', encoding='utf-8') as sink_out, \
            open(os.path.join(out, 'source.log'), 'w', encoding='utf-8') as source_out:
        command = [args.python, '-u', os.path.join(HERE, 'emu_sink.py'), '--port', str(port)]
        sink = subprocess.Popen(command + ['--capture', captures['received']] + options,
                                stdout=sink_out, stderr=subprocess.STDOUT, env=env)
        try:
            deadline = time.monotonic() + READY_TIMEOUT_S
            while 'READY' not in read(sink_log):
                if sink.poll() is not None or time.monotonic() > deadline:
                    return 'the sink did not start'
                time.sleep(0.1)
            command = [args.example, f'127.0.0.1:{port}', SINK_ADDRESS, captures['sent']]
            code = subprocess.run(command + [str(args.duration), str(rounds)], stdout=source_out,
                                  stderr=subprocess.STDOUT, env=env, timeout=60 + 2 * rounds * args.duration).returncode
            # The sink writes its capture as packets come
            time.sleep(0.3)
            return f'the example ended with {code}' if code else None
        except subprocess.TimeoutExpired:
            return 'the example did not end'
        finally:
            sink.terminate()
            sink.wait(10)
            if controllers:
                controllers.stop()


def run_case(args, name, port):
    options, rounds = CASES[name]
    out = os.path.join(args.out, f'stack-{name}')
    os.makedirs(out, exist_ok=True)
    captures = {'sent': os.path.join(out, 'bluecaster.pklg'), 'received': os.path.join(out, 'sink.pklg')}
    for path in captures.values():
        if os.path.exists(path):
            os.remove(path)
    failure = stream(args, out, options, rounds, port, captures)
    failures = [failure] if failure else []
    line, expected = EXPECTED_LINES.get(name, ('', None))
    found = read(os.path.join(out, 'source.log')).count(line)
    if expected is not None and found != expected:
        failures.append(f'"{line}" logged {found} times, expected {expected}')
    reports = {}
    for side, capture in captures.items():
        if not os.path.exists(capture):
            return failures + [f'{side}: no capture'], ''
        r = reports[side] = decode(args, out, side, capture, ['--received'] if side == 'received' else [])
        if r['streams'] != rounds:
            failures.append(f"{side}: {r['streams']} streams, expected {rounds}")
        if not re.match(rt.CONFIG_PATTERN['sbc'], r['config'] or ''):
            failures.append(f"{side}: configuration {r['config']}")
        if not r['result_ok']:
            failures += [f'{side}: {p}' for p in r['problems'] or ['the result is not OK']]
    sent, received = reports['sent'], reports['received']
    counts = [(r['packets'], r['frames']) for r in (sent, received)]
    if counts[0] != counts[1]:
        failures.append(f'packets and frames sent {counts[0]}, received {counts[1]}')
    if (sent['audio_s'] or 0) < 0.9 * args.duration:
        failures.append(f"{sent['audio_s']} s of audio")
    notes = ''
    if sent['wav'] and received['wav']:
        with open(sent['wav'], 'rb') as a, open(received['wav'], 'rb') as b:
            if a.read() != b.read():
                failures.append('the audio differs')
        ok, notes = rt.tone_check(received['wav'])
        if not ok:
            failures.append('not the test tone')
    else:
        failures.append('no audio')
    return failures, f"{sent['packets']} packets, {sent['frames']} frames, {sent['audio_s']} s; {notes}"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('cases', nargs='*', metavar='case', help=f"of {', '.join(CASES)} (default: all)")
    parser.add_argument('--decoder', required=True, help='bluecaster_decode')
    target = os.environ.get('CARGO_TARGET_DIR', os.path.join(REPO, 'target'))
    parser.add_argument('--example', default=os.path.join(target, 'debug', 'examples', exe('host_smoke')))
    parser.add_argument('--python', default=venv_python(os.path.join(HERE, '.venv')), help='runs the sink')
    parser.add_argument('--rust-controller', metavar='PROGRAM',
                        help='use the controllers of this bluecaster-emu instead of Bumble\'s')
    parser.add_argument('--port', type=int, default=47700, help='the first of one TCP port per case')
    parser.add_argument('--duration', type=float, default=5, help='seconds per round')
    parser.add_argument('--out', default=os.path.join(HERE, 'out'))
    args = parser.parse_args()
    unknown = [c for c in args.cases if c not in CASES]
    if unknown:
        parser.error(f"no such case: {', '.join(unknown)}")
    failed = 0
    for i, name in enumerate(args.cases or CASES):
        failures, detail = run_case(args, name, args.port + i)
        failed += bool(failures)
        print(f"{'FAIL' if failures else 'PASS'} {name}: {detail}", flush=True)
        for f in failures:
            print(f'     {f}', flush=True)
    return min(failed, 100)


if __name__ == '__main__':
    sys.exit(main())
