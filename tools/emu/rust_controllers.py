"""Starts bluecaster-emu, the virtual controllers written in Rust
(docs/virtual-controller-dev.md), in place of Bumble's. Only the standard
library."""

import subprocess
import threading

READY_TIMEOUT_S = 20


class RustControllers:
    """The running program. ports: one TCP port per controller, control: its
    control channel's"""

    def __init__(self, program, controllers, log_path):
        """controllers: (TCP port or 0 for any, address, capture file or None,
        more options of the controller such as '--le')"""
        command = [program, '--control', '0']
        for port, address, capture, *options in controllers:
            command += ['--controller', str(port), address] + (['--capture', capture] if capture else []) + options
        with open(log_path, 'w', encoding='utf-8') as log:
            self.process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=log, text=True, encoding='utf-8')
        # Ends the wait for a line that does not come
        limit = threading.Timer(READY_TIMEOUT_S, self.process.kill)
        limit.start()
        ready = self.process.stdout.readline().split()
        limit.cancel()
        if ready[:1] != ['READY']:
            self.stop()
            raise RuntimeError(f'the Rust controllers did not start, see {log_path}')
        ports = [int(word.rpartition(':')[2]) for word in ready[1:]]
        self.ports, self.control = ports[:-1], ports[-1]

    def stop(self):
        self.process.kill()
        self.process.wait(10)
        self.process.stdout.close()
