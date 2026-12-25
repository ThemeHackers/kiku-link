"""A client of the debug peer's command channel (standard library only).

    with PeerClient('127.0.0.1', 9021) as peer:
        peer.do('start_role', role='hid')
        peer.wait('ready', timeout=20)
        typed = peer.do('type', text='hello')
"""

import json
import socket
import threading
import time


class PeerError(Exception):
    """The peer refused a command, or something waited for never came"""


def matches(expected, actual):
    """Whether `actual` has everything `expected` names: objects may have more
    keys, everything else must be equal"""
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(k in actual and matches(v, actual[k]) for k, v in expected.items())
    if isinstance(expected, list):
        return (isinstance(actual, list) and len(actual) == len(expected)
                and all(matches(e, a) for e, a in zip(expected, actual)))
    return expected == actual


class PeerClient:
    def __init__(self, host, port, token=None, timeout=10):
        self.sock = socket.create_connection((host, port), timeout)
        self.sock.settimeout(None)
        self.changed = threading.Condition()
        self.replies, self.events, self.next_id, self.closed = {}, [], 0, False
        self.seen = set()
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()
        try:
            self.do('auth', timeout, token=token or '')
            # What happened before this client came
            for e in self.do('log', timeout)['entries']:
                if e['dir'] != 'sent':
                    self._event({'event': e['kind'], **{k: v for k, v in e.items() if k not in ('kind', 'dir')}})
        except BaseException:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()

    def _event(self, message):
        with self.changed:
            if message['seq'] not in self.seen:
                self.seen.add(message['seq'])
                self.events.append(message)
                self.events.sort(key=lambda e: e['seq'])
                self.changed.notify_all()

    def _read(self):
        try:
            with self.sock.makefile('r', encoding='utf-8') as lines:
                for line in lines:
                    message = json.loads(line)
                    if 'event' in message:
                        self._event(message)
                        continue
                    with self.changed:
                        self.replies[message['id']] = message
                        self.changed.notify_all()
        except (OSError, ValueError):
            pass
        with self.changed:
            self.closed = True
            self.changed.notify_all()

    def _until(self, take, timeout, what):
        deadline = time.monotonic() + timeout
        with self.changed:
            while True:
                found = take()
                if found is not None:
                    return found
                if self.closed:
                    raise PeerError(f'{what}: the peer closed the connection')
                left = deadline - time.monotonic()
                if left <= 0:
                    raise PeerError(f'{what}: nothing in {timeout} s')
                self.changed.wait(left)

    def start(self, cmd, **arguments):
        """Sends a command without waiting; give the result to finish()"""
        with self.changed:
            self.next_id += 1
            number = self.next_id
        self.sock.sendall(json.dumps({'id': number, 'cmd': cmd, **arguments}).encode() + b'\n')
        return number, cmd

    def finish(self, started, timeout=60):
        number, cmd = started
        reply = self._until(lambda: self.replies.pop(number, None), timeout, cmd)
        if not reply['ok']:
            raise PeerError(f'{cmd}: {reply["error"]}')
        return reply['result']

    def do(self, cmd, timeout=60, **arguments):
        """Runs a command and returns its result; PeerError if it fails"""
        return self.finish(self.start(cmd, **arguments), timeout)

    def wait(self, event, timeout=10, **match):
        """The first event of this kind with these fields that no wait()
        returned yet, also one that came before the call"""
        def take():
            for i, e in enumerate(self.events):
                if e['event'] == event and matches(match, e):
                    return self.events.pop(i)
            return None
        return self._until(take, timeout, f'waiting for {event}')
