"""OBEX object push, both sides, without any Bluetooth (standard library only).

Written from the OBEX (IrOBEX 1.5) and Object Push Profile specifications:
Connect, Put, Disconnect and Abort, with the packet size both sides agree on.
Bytes come in through feed() and go out through a callback, so the same code
runs on Bumble's RFCOMM and in the tests.
"""

import asyncio
import hashlib
import os
import re
import struct
import time

CONNECT, DISCONNECT, PUT, GET, SET_PATH, ABORT = 0x80, 0x81, 0x02, 0x03, 0x85, 0xFF
FINAL = 0x80
CONTINUE, SUCCESS = 0x90, 0xA0
BAD_REQUEST, FORBIDDEN, TOO_LARGE, INTERNAL_ERROR, NOT_IMPLEMENTED = 0xC0, 0xC3, 0xCD, 0xD0, 0xD1
RESPONSE_NAMES = {
    CONTINUE: 'Continue', SUCCESS: 'Success', BAD_REQUEST: 'Bad Request', 0xC1: 'Unauthorized',
    FORBIDDEN: 'Forbidden', 0xC4: 'Not Found', 0xC6: 'Not Acceptable', 0xCB: 'Length Required',
    TOO_LARGE: 'Requested Entity Too Large', 0xCF: 'Unsupported Media Type', INTERNAL_ERROR: 'Internal Server Error',
    NOT_IMPLEMENTED: 'Not Implemented', 0xD3: 'Service Unavailable',
}
NAME, TYPE, LENGTH, BODY, END_OF_BODY = 0x01, 0x42, 0xC3, 0x48, 0x49
VERSION = 0x10
MIN_PACKET = 255                # every device takes this much
DEFAULT_MAX_PACKET = 0x2000


class ObexError(Exception):
    """The other side broke the protocol, or refused a request (`code`)"""

    def __init__(self, message, code=None):
        super().__init__(message)
        self.code = code


def encode_header(hid, value):
    """One header; its two top bits say how the value is written"""
    kind = hid >> 6
    if kind == 0:
        data = value.encode('utf-16-be') + b'\0\0' if value else b''
    elif kind == 1:
        data = bytes(value)
    elif kind == 2:
        return struct.pack('>BB', hid, value)
    else:
        return struct.pack('>BI', hid, value)
    return struct.pack('>BH', hid, 3 + len(data)) + data


def decode_headers(data):
    """[(header ID, value)], in order"""
    headers, i = [], 0
    while i < len(data):
        hid, kind = data[i], data[i] >> 6
        if kind >= 2:
            size = 2 if kind == 2 else 5
            if i + size > len(data):
                raise ObexError('a header is cut short')
            value = int.from_bytes(data[i + 1:i + size], 'big')
        else:
            size = int.from_bytes(data[i + 1:i + 3], 'big') if i + 3 <= len(data) else 0
            if size < 3 or i + size > len(data):
                raise ObexError('a header has a wrong length')
            value = bytes(data[i + 3:i + size])
            if kind == 0:
                try:
                    value = value.decode('utf-16-be').split('\0', 1)[0]
                except UnicodeDecodeError:
                    raise ObexError('a text header is not UTF-16') from None
        headers.append((hid, value))
        i += size
    return headers


def packet(code, headers=b'', fields=b''):
    return struct.pack('>BH', code, 3 + len(fields) + len(headers)) + fields + headers


class PacketReader:
    """Cuts a byte stream into packets of at most `max_packet` bytes"""

    def __init__(self, max_packet):
        self.max_packet = max_packet
        self.buffer = bytearray()

    def feed(self, data):
        self.buffer += data
        packets = []
        while len(self.buffer) >= 3:
            size = int.from_bytes(self.buffer[1:3], 'big')
            if not 3 <= size <= self.max_packet:
                raise ObexError(f'a packet of {size} bytes, expected 3 to {self.max_packet}')
            if len(self.buffer) < size:
                break
            packets.append(bytes(self.buffer[:size]))
            del self.buffer[:size]
        return packets


# Device names Windows reserves, whatever the extension
_RESERVED = re.compile(r'(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[0-9\u00b9\u00b2\u00b3])\s*(\.|$)', re.I)


def safe_name(name):
    """A file name of our own directory made from the name the sender gave: no
    path, no characters or names Windows treats specially"""
    name = re.split(r'[/\\]', name or '')[-1]
    name = re.sub(r'[\x00-\x1f\x7f-\x9f\u200e\u200f\u202a-\u202e\u2066-\u2069<>:"|?*]', '_', name)
    name = name.encode('utf-8', 'replace').decode('utf-8').strip(' ').rstrip('. ')
    if _RESERVED.match(name):
        name = '_' + name
    stem, ext = os.path.splitext(name)
    ext = ext[:20]
    # 200 UTF-8 bytes: file systems count 255 bytes or 255 UTF-16 units
    stem = stem.encode()[:200 - len(ext.encode())].decode('utf-8', 'ignore')
    return (stem + ext).rstrip('. ') or 'unnamed'


class Inbox:
    """The directory files are received into, and what arrived there. A file
    has a temporary name until it is complete; an existing file is never
    overwritten."""

    def __init__(self, directory, max_size):
        self.directory, self.max_size = directory, max_size
        self.files = []
        self._parts = 0
        os.makedirs(directory, exist_ok=True)

    def open(self, name):
        return IncomingFile(self, name)

    def part_path(self):
        self._parts += 1
        return os.path.join(self.directory, f'.incoming-{os.getpid()}-{id(self):x}-{self._parts}.part')

    def place(self, part, name):
        """Moves a complete file to its name, or to "name (n)" """
        stem, ext = os.path.splitext(name)
        for n in range(10000):
            path = os.path.join(self.directory, f'{stem} ({n}){ext}' if n else name)
            try:
                # Claims the name first: a rename would overwrite on POSIX
                os.close(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY))
            except FileExistsError:
                continue
            os.replace(part, path)
            return path
        raise OSError('no free file name')


class IncomingFile:
    def __init__(self, inbox, name):
        self.inbox, self.sent_name, self.name = inbox, name, safe_name(name)
        self.type = self.announced = None
        self.size, self.hash, self.started = 0, hashlib.sha256(), time.monotonic()
        self.part = inbox.part_path()
        self.file = open(self.part, 'xb')

    def write(self, data):
        self.file.write(data)
        self.hash.update(data)
        self.size += len(data)

    def finish(self):
        self.file.close()
        path = self.inbox.place(self.part, self.name)
        info = {'name': os.path.basename(path), 'sent_name': self.sent_name, 'type': self.type, 'size': self.size,
                'announced_size': self.announced, 'sha256': self.hash.hexdigest(), 'path': path,
                'seconds': round(time.monotonic() - self.started, 3)}
        self.inbox.files.append(info)
        return info

    def discard(self):
        self.file.close()
        if os.path.exists(self.part):
            os.remove(self.part)


class ObexServer:
    """One connection of the receiving side. send(bytes) answers; event(kind,
    **fields) tells what happened: file_received, file_refused, file_aborted
    and obex_error. After obex_error by the sender, `closed` is set and the
    connection is of no use any more."""

    def __init__(self, inbox, send, event, max_packet=DEFAULT_MAX_PACKET):
        self.inbox, self.send, self.event, self.max_packet = inbox, send, event, max_packet
        self.reader = PacketReader(max_packet)
        self.connected = self.closed = False
        self.incoming = None

    def feed(self, data):
        if self.closed:
            return
        try:
            for p in self.reader.feed(data):
                self._request(p)
        except ObexError as e:
            self.send(packet(BAD_REQUEST))
            self.closed = True
            self._drop('obex_error', error=str(e))
        except OSError as e:
            self.send(packet(INTERNAL_ERROR))
            self._drop('obex_error', error=f'the file could not be written ({e.strerror})')

    def close(self):
        """The connection went down"""
        self.closed = True
        if self.incoming is not None:
            self._drop('file_aborted', reason='the connection closed')

    def _drop(self, kind, **fields):
        if self.incoming is not None:
            fields.update(name=self.incoming.name, size=self.incoming.size)
            self.incoming.discard()
            self.incoming = None
        self.event(kind, **fields)

    def _request(self, p):
        code = p[0]
        if code == CONNECT:
            if len(p) < 7:
                raise ObexError('the Connect request is cut short')
            decode_headers(p[7:])
            self.connected = True
            self.send(packet(SUCCESS, fields=struct.pack('>BBH', VERSION, 0, self.max_packet)))
        elif code == DISCONNECT:
            self.connected = False
            self.send(packet(SUCCESS))
        elif code == ABORT:
            self.send(packet(SUCCESS))
            if self.incoming is not None:
                self._drop('file_aborted', reason='the sender aborted')
        elif code & ~FINAL == PUT:
            self._put(decode_headers(p[3:]), bool(code & FINAL))
        else:
            self.send(packet(NOT_IMPLEMENTED))

    def _refuse(self, code, reason):
        self.send(packet(code))
        self._drop('file_refused', reason=reason, code=RESPONSE_NAMES[code])

    def _put(self, headers, final):
        if not self.connected:
            return self._refuse(BAD_REQUEST, 'Put without Connect')
        values = dict(headers)
        body = [v for h, v in headers if h in (BODY, END_OF_BODY)]
        if self.incoming is None:
            if final and not body:
                # A Put without a body asks to delete the file
                return self._refuse(FORBIDDEN, 'a request to delete a file')
            self.incoming = self.inbox.open(values.get(NAME, ''))
        f = self.incoming
        if NAME in values and not f.sent_name:
            f.sent_name, f.name = values[NAME], safe_name(values[NAME])
        if TYPE in values:
            f.type = values[TYPE].rstrip(b'\0').decode('ascii', 'replace')
        if LENGTH in values:
            f.announced = values[LENGTH]
        if max(f.announced or 0, f.size + sum(map(len, body))) > self.inbox.max_size:
            return self._refuse(TOO_LARGE, f'larger than {self.inbox.max_size} bytes')
        for data in body:
            f.write(data)
        if not final:
            return self.send(packet(CONTINUE))
        info = f.finish()
        self.incoming = None
        self.send(packet(SUCCESS))
        self.event('file_received', **info)


class ObexClient:
    """The sending side. send(bytes) writes to the connection; feed() takes
    what arrives; close() ends what is waited for."""

    def __init__(self, send, max_packet=DEFAULT_MAX_PACKET, timeout=30):
        self.send, self.max_packet, self.timeout = send, max_packet, timeout
        self.reader = PacketReader(max_packet)
        self.answers = asyncio.Queue()
        self.peer_max = MIN_PACKET

    def feed(self, data):
        try:
            for p in self.reader.feed(data):
                self.answers.put_nowait(p)
        except ObexError as e:
            self.answers.put_nowait(e)

    def close(self):
        self.answers.put_nowait(ObexError('the connection closed'))

    async def _ask(self, p, *expected):
        self.send(p)
        try:
            answer = await asyncio.wait_for(self.answers.get(), self.timeout)
        except asyncio.TimeoutError:
            raise ObexError(f'no answer in {self.timeout} s') from None
        if isinstance(answer, ObexError):
            raise answer
        code = answer[0]
        if code not in expected:
            raise ObexError(f'the receiver answered {RESPONSE_NAMES.get(code, "unknown")} (0x{code:02X})', code)
        return answer

    async def connect(self):
        """Returns the packet size to use: the smaller of both sides'"""
        answer = await self._ask(packet(CONNECT, fields=struct.pack('>BBH', VERSION, 0, self.max_packet)), SUCCESS)
        if len(answer) < 7:
            raise ObexError('the Connect answer is cut short')
        self.peer_max = max(MIN_PACKET, min(self.max_packet, int.from_bytes(answer[5:7], 'big')))
        return self.peer_max

    async def put(self, name, data, mime=None, abort_after=None):
        """Sends one file; the number of Put requests. With abort_after, sends
        Abort once that many bytes are out instead of the rest."""
        pending = [encode_header(NAME, name)]
        if mime:
            pending.append(encode_header(TYPE, mime.encode('ascii') + b'\0'))
        pending.append(encode_header(LENGTH, len(data)))
        room = self.peer_max - 3
        if max(map(len, pending)) > room:
            raise ObexError('the name or type does not fit into one packet')
        sent = requests = 0
        while True:
            headers = b''
            while pending and len(headers) + len(pending[0]) <= room:
                headers += pending.pop(0)
            last = False
            space = room - len(headers) - 3
            if not pending and space >= 0:
                chunk = data[sent:sent + space]
                last = sent + len(chunk) == len(data)
                if chunk or last:
                    headers += encode_header(END_OF_BODY if last else BODY, chunk)
                sent += len(chunk)
            requests += 1
            if abort_after is not None and (last or sent >= abort_after):
                # The last packet is held back: it would complete the file
                if not last:
                    await self._ask(packet(PUT, headers), CONTINUE)
                await self._ask(packet(ABORT), SUCCESS)
                return requests
            await self._ask(packet(PUT | FINAL if last else PUT, headers), SUCCESS if last else CONTINUE)
            if last:
                return requests

    async def disconnect(self):
        await self._ask(packet(DISCONNECT), SUCCESS)
