"""The command channel of the debug peer: one JSON object per line over TCP
(standard library only).

    -> {"id": 1, "cmd": "type", "text": "hello"}
    <- {"id": 1, "ok": true, "result": {...}}
    <- {"id": 1, "ok": false, "error": "..."}
    <- {"event": "connected", "seq": 12, "time": 1766534400.123, ...}

With a token, the first line has to be {"id": 0, "cmd": "auth", "token": "..."}.
"""

import asyncio
import hmac
import ipaddress
import json
import time

MIN_TOKEN = 12
AUTH_TIMEOUT_S = 10
MAX_LINE = 1 << 20
LOG_LIMIT = 100_000


class CommandError(Exception):
    """A command that cannot be done, with the reason for the client"""


def check_listen(host, token):
    """Why the channel must not be opened on this address, or None. Only an
    address of this PC itself does without a token."""
    try:
        loopback = ipaddress.ip_address(host).is_loopback
    except ValueError:
        loopback = host == 'localhost'
    if token is not None and len(token) < MIN_TOKEN:
        return f'the token is too short: use {MIN_TOKEN} characters or more'
    if not loopback and token is None:
        return f'listening on {host} needs a token (--token or BLUECASTER_PEER_TOKEN)'
    return None


class Record:
    """Everything the peer sent, received and noticed, with times. Events go
    to the listeners as well."""

    def __init__(self):
        self.entries, self.seq, self.listeners = [], 0, set()

    def add(self, direction, kind, **fields):
        """direction: "sent", "received" or "event" """
        self.seq += 1
        entry = {'seq': self.seq, 'time': round(time.time(), 4), 'dir': direction, 'kind': kind, **fields}
        self.entries.append(entry)
        if len(self.entries) > LOG_LIMIT:
            del self.entries[:LOG_LIMIT // 10]
        return entry

    def event(self, kind, direction='event', **fields):
        entry = self.add(direction, kind, **fields)
        message = {'event': kind, **{k: v for k, v in entry.items() if k not in ('kind', 'dir')}}
        for listener in list(self.listeners):
            listener(message)

    def select(self, since=0, direction=None, kind=None, limit=None):
        found = [e for e in self.entries if e['seq'] > since and direction in (None, e['dir'])
                 and kind in (None, e['kind'])]
        return found[-limit:] if limit else found


class ControlServer:
    """Serves `run(cmd, arguments)`, a coroutine function that raises
    CommandError, to any number of clients"""

    def __init__(self, run, record, token=None):
        self.run, self.record, self.token = run, record, token
        self.server = None
        self.writers = set()

    async def start(self, host, port):
        """Returns the port in use (`port` 0: a free one)"""
        problem = check_listen(host, self.token)
        if problem:
            raise ValueError(problem)
        self.server = await asyncio.start_server(self._client, host, port, limit=MAX_LINE)
        return self.server.sockets[0].getsockname()[1]

    def close(self):
        if self.server:
            self.server.close()
        for w in list(self.writers):
            w.close()

    def _authenticated(self, message):
        token = message.get('token')
        return (message.get('cmd') == 'auth' and isinstance(token, str)
                and hmac.compare_digest(token.encode('utf-8', 'surrogatepass'), self.token.encode()))

    async def _client(self, reader, writer):
        tasks = set()

        def send(message):
            if not writer.is_closing():
                writer.write(json.dumps(message).encode() + b'\n')

        async def answer(message):
            arguments = {k: v for k, v in message.items() if k not in ('id', 'cmd')}
            reply = {'id': message.get('id')}
            try:
                reply.update(ok=True, result=await self.run(message.get('cmd'), arguments))
            except CommandError as e:
                reply.update(ok=False, error=str(e))
            except Exception as e:   # a bug or a Bumble error: told, the peer goes on
                reply.update(ok=False, error=f'{type(e).__name__}: {e}')
            except asyncio.CancelledError:
                # Bumble cancels what waits on a link that went down
                if writer.is_closing() or self.server is None:
                    raise
                reply.update(ok=False, error='interrupted: the link went down')
            send(reply)

        self.writers.add(writer)
        try:
            if self.token is not None:
                line = await asyncio.wait_for(reader.readline(), AUTH_TIMEOUT_S)
                message = self._parse(line)
                if message is None or not self._authenticated(message):
                    send({'id': (message or {}).get('id'), 'ok': False, 'error': 'wrong or missing token'})
                    return
                send({'id': message.get('id'), 'ok': True, 'result': {}})
            self.record.listeners.add(send)
            while line := await reader.readline():
                message = self._parse(line)
                if message is None:
                    # Not a client of ours. Closing keeps a web page from
                    # smuggling commands in the body of an HTTP request.
                    send({'id': None, 'ok': False, 'error': 'expected one JSON object per line'})
                    return
                if self.token is None and message.get('cmd') == 'auth':
                    send({'id': message.get('id'), 'ok': True, 'result': {}})   # nothing to check
                    continue
                task = asyncio.ensure_future(answer(message))
                tasks.add(task)
                task.add_done_callback(tasks.discard)
        except (asyncio.TimeoutError, ConnectionError, ValueError):
            pass   # too slow with the token, gone, or a line over MAX_LINE
        finally:
            self.record.listeners.discard(send)
            self.writers.discard(writer)
            # Commands under way finish: a typed text is not cut short
            try:
                await writer.drain()
            except ConnectionError:
                pass
            writer.close()

    @staticmethod
    def _parse(line):
        try:
            message = json.loads(line)
        except (ValueError, RecursionError):
            return None
        return message if isinstance(message, dict) else None
