#!/usr/bin/env python3
"""The real window (bluecaster) against a real core on a virtual adapter, on a
system with a screen: `bluecaster-core --cli --ipc` streams to the emulated
headphones, and the window must open and reach the core over its socket. Then
a window without a core: it must start the bluecaster-core beside it, which
goes on when the window ends, and `--quit` must end both. On macOS, the menus,
the Dock icon and the item in the menu bar must work, and quitting the
application must end the core too.

  ui_smoke.py --bluecaster <bluecaster-core> --window <bluecaster> --out <dir>

`--shot` also draws the window's Home screen into <dir>/home.png, with a made-up
state (the window must be built with the ui-shot feature).

Not on Windows, where the window would be the user's own desktop's.
"""
# SPDX-License-Identifier: Apache-2.0 OR MIT

import argparse
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

from emu_platform import WINDOWS
from run_test import SINK_ADDRESS, free_port, read_text, start_sink

# How long the core streams, and how long the window may take to connect
STREAM_S = 60
CONNECT_S = 40
# What the window logs (ui.log)
WANTED = [r'\[main\] shown', r'core connected \(']

# The smallest state the window takes, with one device
DEMO_STATE = {
    'adapter': {'status': 'ready', 'adapters': []},
    'devices': [{'address': SINK_ADDRESS, 'name': 'Test Headphones', 'saved': True, 'audio': True}],
    'scanning': False,
    'stream': {'state': 'idle', 'message': {'key': 'status.idle', 'args': []}},
    'profiles': [],
    'active_profile': '',
    'settings': {
        'language': 'en', 'theme': 'light', 'start_with_windows': False, 'start_minimized': False,
        'minimize_to_tray': True, 'check_updates_on_startup': False, 'include_prereleases': False,
        'media_keys': False, 'developer_mode': False, 'bt_chip_pid': 0, 'bt_chip_fw_stem': '',
        'afh': 'auto', 'remote_sink': 'auto',
    },
    'update': {'checking': False, 'current_version': '3.0.4'},
    'config_dir': '',
}


def stop(process):
    if process and process.poll() is None:
        process.terminate()
        try:
            process.wait(10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def connects(args, out, config):
    """The window beside a streaming core -> what is wrong"""
    env = dict(os.environ, BLUECASTER_CONFIG_DIR=config, BLUECASTER_INSTANCE='ui-smoke')
    port = free_port(9301)
    sink = start_sink(port, os.path.join(out, 'sink.pklg'), os.path.join(out, 'sink.log'))
    core = window = None
    try:
        with open(os.path.join(out, 'core.log'), 'w') as core_log, open(os.path.join(out, 'window.log'), 'w') as log:
            # No bluecaster-core may be beside this window: it would start
            # that one before this core has its socket
            core = subprocess.Popen(
                [args.bluecaster, '--cli', '--hci-tcp', f'127.0.0.1:{port}', '-d', SINK_ADDRESS, '-c', 'sbc',
                 '--test-tone', '--duration', str(STREAM_S), '--ipc'],
                stdout=core_log, stderr=subprocess.STDOUT, env=env)
            window = subprocess.Popen([args.window], stdout=log, stderr=subprocess.STDOUT, env=env)
            deadline = time.time() + CONNECT_S
            missing = WANTED
            while missing and time.time() < deadline and window.poll() is None:
                time.sleep(0.5)
                ui_log = ''.join(read_text(f) for f in glob.glob(os.path.join(config, 'logs', '*', 'ui.log')))
                missing = [w for w in WANTED if not re.search(w, ui_log)]
            # It also draws the state it got
            time.sleep(3)
            failures = [f'the window never logged "{w}"' for w in missing]
            if window.poll() is not None:
                failures.append(f'the window ended with {window.returncode}')
            if core.poll() is not None:
                failures.append(f'the core ended with {core.returncode}')
            return failures
    finally:
        stop(window)
        stop(core)
        stop(sink)
        shutil.copytree(os.path.join(config, 'logs'), os.path.join(out, 'logs'), dirs_exist_ok=True)


def wait_until(done, seconds):
    deadline = time.time() + seconds
    while not done():
        if time.time() >= deadline:
            return False
        time.sleep(0.2)
    return True


def starts_core(args, out, config):
    """A window without a core -> what is wrong"""
    # Both programs in one folder, as they are installed
    programs = tempfile.mkdtemp(prefix='bc-ui-app-', dir='/tmp')
    core = shutil.copy2(args.bluecaster, os.path.join(programs, 'bluecaster-core'))
    program = shutil.copy2(args.window, os.path.join(programs, 'bluecaster'))
    env = dict(os.environ, BLUECASTER_CONFIG_DIR=config, BLUECASTER_INSTANCE='ui-start')

    def quit_core():
        """The exit code: 0 a core ran and ended, 2 none ran"""
        return subprocess.run([core, '--quit'], env=env, timeout=30, capture_output=True).returncode

    def ui_log():
        return ''.join(read_text(f) for f in glob.glob(os.path.join(config, 'logs', '*', 'ui.log')))

    def connections():
        return len(re.findall(r'core connected \(', ui_log()))

    window = None
    failures = []
    try:
        with open(os.path.join(out, 'window-start.log'), 'w') as log:
            for run, what in enumerate(('that started the core', 'that found it running'), 1):
                window = subprocess.Popen([program], stdout=log, stderr=subprocess.STDOUT, env=env)
                if not wait_until(lambda: connections() >= run or window.poll() is not None, CONNECT_S):
                    failures.append(f'the window {what} did not connect')
                elif window.poll() is not None:
                    failures.append(f'the window {what} ended with {window.returncode}')
                if failures:
                    return failures
                if run == 1:
                    # Its core goes on
                    stop(window)
            if (code := quit_core()) != 0:
                failures.append(f'no core to end after the first window ended (--quit: {code})')
            if not wait_until(lambda: window.poll() is not None, 20):
                failures.append('the window did not end with the core')
            if sys.platform != 'darwin' or failures:
                return failures
            # Quit as the Dock's menu does it
            window = subprocess.Popen([program], stdout=log, stderr=subprocess.STDOUT, env=env)
            if not wait_until(lambda: connections() >= 3 or window.poll() is not None, CONNECT_S):
                return ['the window to quit did not connect']
            failures += mac_menus(out, window, ui_log)
            failures += mac_status_item(out, window, ui_log)
            quit_app = f'$.NSRunningApplication.runningApplicationWithProcessIdentifier({window.pid}).terminate'
            osascript(out, 'quit', '-l', 'JavaScript', '-e', f'ObjC.import("AppKit"); {quit_app}')
            if not wait_until(lambda: window.poll() is not None, 20):
                return [*failures, 'the application did not quit']
            # The core was asked and needs a moment; --quit would end one that
            # was not
            time.sleep(8)
            if (code := quit_core()) != 2:
                failures.append(f'the core went on after the application quit (--quit: {code})')
            return failures
    finally:
        stop(window)
        quit_core()
        shutil.copytree(os.path.join(config, 'logs'), os.path.join(out, 'logs-start'), dirs_exist_ok=True)
        shutil.rmtree(programs, ignore_errors=True)


def osascript(out, name, *arguments):
    """What a script says, kept in <out>/<name>.txt; None when it failed"""
    try:
        r = subprocess.run(['osascript', *arguments], timeout=30, capture_output=True, text=True)
    except subprocess.TimeoutExpired:
        r = subprocess.CompletedProcess([], 1, '', 'no answer in time')
    with open(os.path.join(out, f'{name}.txt'), 'w') as f:
        f.write(f'{r.returncode}\n{r.stdout}{r.stderr}')
    return None if r.returncode else r.stdout.strip()


def mac_menus(out, window, ui_log):
    """The menu bar, the window closed from it, and opened again from the
    Dock -> what is wrong. Only where this process may control the screen:
    what cannot be asked is said and not counted."""
    process = f'tell application "System Events" to tell (first process whose unix id is {window.pid})'
    names = osascript(out, 'menus', '-e', f'{process} to get name of menu bar items of menu bar 1')
    if names is None:
        print('The menus were not checked: this process may not control the screen')
        return []
    print(f'Menus: {names}')
    failures = [f'no menu "{m}"' for m in ('Edit', 'Window') if m not in names.split(', ')]
    close = 'click menu item "Close Window" of menu 1 of menu bar item "Window" of menu bar 1'
    if osascript(out, 'close', '-e', f'{process} to {close}') is None:
        return [*failures, 'the menu did not close the window']
    if not wait_until(lambda: '[main] closed' in ui_log(), 20):
        failures.append('the window did not close')
    time.sleep(2)
    if window.poll() is not None:
        return [*failures, f'the application ended with its window ({window.returncode})']
    shown = ui_log().count('[main] shown')
    dock = 'tell application "System Events" to tell process "Dock" to click UI element "bluecaster" of list 1'
    if osascript(out, 'dock', '-e', dock) is None:
        return [*failures, 'the Dock has no icon to click']
    if not wait_until(lambda: ui_log().count('[main] shown') > shown, 20):
        failures.append('a click on the Dock icon did not open the window')
    return failures


def mac_status_item(out, window, ui_log):
    """The item in the menu bar, and the window opened from its menu -> what
    is wrong. What cannot be asked is said and not counted, as in mac_menus"""
    if 'menu bar item shown' not in ui_log():
        return ['the window never logged its menu bar item']
    process = f'tell application "System Events" to tell (first process whose unix id is {window.pid})'
    if osascript(out, 'status-bars', '-e', f'{process} to get count of menu bars') is None:
        print('The menu bar item was not checked: this process may not control the screen')
        return []
    # Menu bar 1 is the application's own; its items beside the clock are 2
    item = 'menu bar item 1 of menu bar 2'
    names = osascript(out, 'status-menu', '-e', f'{process} to get name of menu items of menu 1 of {item}')
    if names is None:
        return ['no item with a menu in the menu bar']
    print(f'Menu bar item: {names}')
    failures = [f'its menu has no "{m}"' for m in ('Open BlueCaster', 'Quit BlueCaster') if m not in names.split(', ')]
    # A picture of the open menu: the click returns when the menu closes, or
    # after some seconds
    click = subprocess.Popen(['osascript', '-e', f'{process} to click {item}'],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    subprocess.run(['screencapture', '-x', os.path.join(out, 'status-menu.png')], timeout=30, check=False)
    osascript(out, 'status-escape', '-e', 'tell application "System Events" to key code 53')
    try:
        click.wait(20)
    except subprocess.TimeoutExpired:
        stop(click)
    shown = ui_log().count('[main] shown')
    closed = ui_log().count('[main] closed')
    close = 'click menu item "Close Window" of menu 1 of menu bar item "Window" of menu bar 1'
    if osascript(out, 'status-close', '-e', f'{process} to {close}') is None or not wait_until(
            lambda: ui_log().count('[main] closed') > closed, 20):
        return [*failures, 'the window did not close before the menu bar item was to open it']
    choose = f'click menu item "Open BlueCaster" of menu 1 of {item}'
    if osascript(out, 'status-open', '-e', f'{process} to {choose}') is None:
        return [*failures, 'the menu bar item took no click']
    if not wait_until(lambda: ui_log().count('[main] shown') > shown, 20):
        failures.append('the menu bar item did not open the window')
    return failures


def draws(args, out, config):
    """The Home screen as a picture -> what is wrong"""
    state = os.path.join(out, 'state.json')
    with open(state, 'w', encoding='utf-8') as f:
        json.dump(DEMO_STATE, f)
    env = dict(os.environ, BLUECASTER_CONFIG_DIR=config, BLUECASTER_UI_DEMO=state,
               BLUECASTER_UI_SHOT=os.path.join(out, 'home'))
    try:
        r = subprocess.run([args.window], env=env, timeout=60, capture_output=True, text=True)
    except subprocess.TimeoutExpired:
        return ['the picture was not drawn in time']
    if r.returncode or not os.path.exists(os.path.join(out, 'home.png')):
        return [f'no picture (exit code {r.returncode}): {r.stderr.strip()}']
    return []


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--bluecaster', required=True, help='bluecaster-core')
    parser.add_argument('--window', required=True, help='bluecaster')
    parser.add_argument('--out', default='ui-smoke-out')
    parser.add_argument('--shot', action='store_true', help='also draw a picture of the window')
    args = parser.parse_args()
    if WINDOWS:
        sys.exit('ui_smoke.py does not run on Windows')
    out = os.path.abspath(args.out)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    # In /tmp: the core's socket is in this folder, and its path must be short
    config = tempfile.mkdtemp(prefix='bc-ui-', dir='/tmp')
    try:
        failures = connects(args, out, config)
        started = os.path.join(config, 'start')
        os.makedirs(os.path.join(started, 'logs'))
        failures += starts_core(args, out, started)
        if args.shot:
            failures += draws(args, out, config)
    finally:
        shutil.rmtree(config, ignore_errors=True)
    for f in failures:
        print(f'FAIL: {f}')
    if failures:
        sys.exit(1)
    print('The window opened, reached the core and started one')


if __name__ == '__main__':
    main()
