"""End-to-end test of the headset microphone over a USB adapter that the core opens itself (Linux).

    sudo env BLUECASTER_EMU_VENV=... python tools/emu/usb_voice_test.py [case ...]

The kernel gets a virtual USB Bluetooth adapter with a voice interface (emu_usbip.py), with emu_sink.py's
controller and headset behind it. The core takes the adapter through usbfs, from the system's own driver
where the case has that, and its isochronous transfers carry the call. Each case is one of run_test.py's
--voice cases with the same checks: the audio is right both ways.

It needs what hci_socket_test.py needs, but for the helper. SCRIPT=usb_voice_test.py hci_socket_test.sh runs
it in a virtual machine.
"""

import argparse
import os
import subprocess
import sys
import time

import run_test
from emu_usbip import PID, VID, UsbAdapter, controllers

CASES = {  # name: (run_test.py's case, the system's driver has the adapter first, every how many reads are lost)
    'cvsd': ('cvsd', False, 0),
    'msbc': ('msbc', False, 0),
    'lc3swb': ('lc3swb', False, 0),
    # Two calls
    'msbc-reopen': ('msbc-reopen', False, 0),
    # 6 ms at a time: nine periods of the tone, so that it stays in phase for the check
    'cvsd-lost': ('cvsd', False, 100),
    # Last: the driver stays loaded
    'msbc-driver': ('msbc', True, 0),
}


def run_case(args, case):
    voice_case, driver, lose = CASES[case]
    if driver:
        subprocess.run(['modprobe', 'btusb'], check=True)
    adapters = []

    def plug_in(port):
        adapters.append(UsbAdapter(port, voice=True, driver=driver))
        adapters[0].lose = lose
        return ['-u', f'{VID:04x}:{PID:04x}']
    out = args.out
    args.out = os.path.join(out, case)
    try:
        failures, detail = run_test.run_voice_case(args, voice_case, args.base_port, plug_in)
        if driver:
            time.sleep(1)
            if not controllers():
                failures.append("the system's driver did not get the adapter back")
    finally:
        args.out = out
        for a in adapters:
            a.unplug()
    adapter = adapters[0]
    detail = f'{detail}; alternate settings {adapter.alts}; USB transfers {adapter.sco_transfers}'
    alt = 2 if voice_case.startswith('cvsd') else 1
    if alt not in adapter.alts or adapter.alts[-1] != 0:
        failures.append(f'alternate settings {adapter.alts}: not {alt}, and 0 at the end')
    if lose and not adapter.sco_transfers['lost']:
        failures.append('no transfer was lost')
    return failures, detail


def main():
    release = os.path.join(os.environ.get('CARGO_TARGET_DIR', os.path.join(run_test.REPO, 'target')), 'release')
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('cases', nargs='*', metavar='case', help=f'default: all of {", ".join(CASES)}')
    parser.add_argument('--bluecaster', default=os.path.join(release, 'bluecaster-core'))
    parser.add_argument('--build-dir', default=os.path.join(run_test.REPO, 'build'))
    parser.add_argument('--out', default=os.path.join(run_test.HERE, 'out', 'usb-voice'))
    parser.add_argument('--duration', type=int, default=6)
    parser.add_argument('--base-port', type=int, default=9101)
    args = parser.parse_args()
    args.decoder = run_test.decoder_path(args.build_dir, 'Release')
    args.out = os.path.abspath(args.out)
    if unknown := set(args.cases) - set(CASES):
        parser.error(f'unknown case {" ".join(sorted(unknown))}')
    if not sys.platform.startswith('linux') or os.geteuid() != 0:
        sys.exit('This test needs Linux and root')
    subprocess.run(['modprobe', 'vhci-hcd'], check=False)
    if not os.path.exists('/sys/devices/platform/vhci_hcd.0/attach'):
        sys.exit('The kernel has no virtual USB port (module vhci-hcd)')
    failed = []
    for case in args.cases or CASES:
        print(f'{case} ...', flush=True)
        failures, detail = run_case(args, case)
        print(f'    {detail}')
        for failure in failures:
            print(f'    - {failure}')
        print(f'  {"FAIL" if failures else "PASS"}  {case}', flush=True)
        if failures:
            failed.append(case)
    print(f'\nFailed: {" ".join(failed)}' if failed else '\nNo failures')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
