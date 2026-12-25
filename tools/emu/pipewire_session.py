#!/usr/bin/env python3
"""A PipeWire session of its own for tests on Linux: pipewire and wireplumber
in an empty runtime folder, with one silent output device. It touches neither
the user's session nor a sound card.

    python tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire

runs a command in one, with its exit status. run_test.py uses PipeWireSession
for the case that captures system sound.

A daemon that ends is started again, so a test can end one (its process ID is
in $XDG_RUNTIME_DIR/<name>.pid) to see what a restart does.

Needs the packages pipewire (with pw-cli, pw-cat and pw-metadata) and
wireplumber, and dbus-daemon where no desktop runs. Standard library only.
"""
# SPDX-License-Identifier: Apache-2.0 OR MIT

import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import wave

DAEMONS = ('pipewire', 'wireplumber')
TOOLS = ('pw-cli', 'pw-cat', 'pw-metadata')
# Tells the Rust tests that they run in such a session
MARK = 'BLUECASTER_PIPEWIRE_SESSION'
SINK = 'test-speakers'
START_TIMEOUT_S = 20


def missing():
    """Why no session can run here, or None"""
    if not sys.platform.startswith('linux'):
        return 'needs Linux'
    gone = [p for p in DAEMONS + TOOLS if not shutil.which(p)]
    return f'needs {", ".join(gone)}' if gone else None


class PipeWireSession:
    """with PipeWireSession(log_folder) as s: run programs with env=s.env"""

    def __init__(self, logs=None):
        self.logs = logs
        self.stopping = threading.Event()
        self.lock = threading.Lock()
        self.children = {}

    def __enter__(self):
        # A socket's path has at most 107 characters: not under the logs
        self.dir = tempfile.mkdtemp(prefix='bc-pw-')
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(('PIPEWIRE_', 'PULSE_', 'DBUS_', 'WIREPLUMBER_'))}
        self.env.update({MARK: '1', 'XDG_RUNTIME_DIR': self.dir})
        for name in ('CONFIG', 'STATE', 'CACHE'):
            self.env[f'XDG_{name}_HOME'] = os.path.join(self.dir, name.lower())
        self.threads = [threading.Thread(target=self._keep, args=(d,), daemon=True) for d in DAEMONS]
        self.bus = None
        try:
            self._start_bus()
            for thread in self.threads:
                thread.start()
            self._wait('the default settings', lambda: 'clock.rate' in self._run('pw-metadata', '-n', 'settings'))
            # The session manager makes the "default" metadata
            self._wait('the session manager', self._metadata_there)
            self.add_sink(SINK)
            self._wait('the default device', lambda: self.default_sink() == SINK)
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        self.stopping.set()
        with self.lock:
            for child in self.children.values():
                child.terminate()
        for thread in self.threads:
            thread.join(10)
        if self.bus:
            self.bus.terminate()
        shutil.rmtree(self.dir, ignore_errors=True)

    def _start_bus(self):
        """A message bus of the session's own: the session manager ends
        without one, and a machine without a desktop has none"""
        if not shutil.which('dbus-daemon'):
            return
        path = os.path.join(self.dir, 'bus')
        address = f'unix:path={path}'
        self.bus = subprocess.Popen(['dbus-daemon', '--session', '--nofork', f'--address={address}'], env=self.env,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.env['DBUS_SESSION_BUS_ADDRESS'] = address
        self._wait('the message bus', lambda: os.path.exists(path) or self.bus.poll() is not None)

    def _keep(self, name):
        log = open(os.path.join(self.logs, f'{name}.log'), 'ab') if self.logs else subprocess.DEVNULL
        while not self.stopping.is_set():
            with self.lock:
                if self.stopping.is_set():
                    break
                child = subprocess.Popen([name], env=self.env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
                self.children[name] = child
            with open(os.path.join(self.dir, f'{name}.pid'), 'w', encoding='utf-8') as f:
                f.write(str(child.pid))
            child.wait()
            self.stopping.wait(0.3)
        if self.logs:
            log.close()

    def _run(self, *cmd):
        try:
            done = subprocess.run(cmd, env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5)
        except subprocess.TimeoutExpired:
            return ''
        return done.stdout

    def _metadata_there(self):
        return any('"default"' in line for line in self._run('pw-cli', 'ls', 'Metadata').splitlines())

    def _wait(self, what, ready):
        end = time.monotonic() + START_TIMEOUT_S
        while not ready():
            if time.monotonic() > end:
                raise RuntimeError(f'PipeWire session: no sign of {what} after {START_TIMEOUT_S} s')
            time.sleep(0.1)

    def add_sink(self, name):
        """A silent output device"""
        self._run('pw-cli', 'create-node', 'adapter',
                  '{ factory.name=support.null-audio-sink media.class=Audio/Sink object.linger=true '
                  f'node.name={name} node.description={name} priority.session=1000 '
                  'audio.rate=48000 audio.position=[ FL FR ] }')

    def default_sink(self):
        found = re.search(r'"name": *"([^"]*)"', self._run('pw-metadata', '0', 'default.audio.sink'))
        return found and found[1]

    def play(self, path):
        """Plays a WAV file on the default output device; the process"""
        return subprocess.Popen(['pw-cat', '--playback', path], env=self.env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def write_tones(path, tones, seconds, rate=48000):
    """A 16-bit WAV file with one (frequency, amplitude) per channel; whole
    numbers of Hz"""
    second = b''.join(
        struct.pack('<h', round(32767 * amplitude * math.sin(2 * math.pi * hz * n / rate)))
        for n in range(rate) for hz, amplitude in tones)
    with wave.open(path, 'wb') as w:
        w.setnchannels(len(tones))
        w.setsampwidth(2)
        w.setframerate(rate)
        for _ in range(seconds):
            w.writeframes(second)


def main(argv):
    if not argv:
        print(__doc__.strip())
        return 2
    why = missing()
    if why:
        print(f'pipewire_session.py: {why}')
        return 1
    logs = tempfile.mkdtemp(prefix='bc-pw-logs-')
    try:
        with PipeWireSession(logs) as session:
            return subprocess.run(argv, env=session.env).returncode
    except RuntimeError as e:
        # What the daemons said, to tell why none came up
        print(f'pipewire_session.py: {e}')
        for name in DAEMONS:
            try:
                with open(os.path.join(logs, f'{name}.log'), encoding='utf-8', errors='replace') as f:
                    print(f'--- {name}\n{f.read()[-4000:]}')
            except OSError:
                pass
        return 1
    finally:
        shutil.rmtree(logs, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
