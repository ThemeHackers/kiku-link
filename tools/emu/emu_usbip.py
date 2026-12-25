"""A virtual USB Bluetooth adapter for Linux, in front of a virtual controller.

Linux only, as root. Plugs an adapter into the kernel's virtual USB port (module vhci-hcd, the USB/IP
interface): the kernel's own Bluetooth driver takes it as it takes a real one. The packets go to a
controller served as H4 over TCP, such as emu_sink.py's.

The interface is the one the kernel's documentation describes (Documentation/usb/usbip_protocol.rst):
a 48-byte header per request, big-endian, then the data, and for an isochronous request 16 bytes for each
of its packets. Only what a Bluetooth adapter needs is here: control, events (interrupt IN 1), ACL data
(bulk IN 2, OUT 2) and with `voice` interface 1 for SCO data (isochronous IN 3, OUT 3), as the Core
specification has it (Vol 4, Part B, 2.1.1).
"""

import collections
import os
import socket
import struct
import threading
import time

VID, PID = 0x1209, 0x0001  # pid.codes' test id
PORT_DIR = '/sys/devices/platform/vhci_hcd.0'
CLASS_DIR = '/sys/class/bluetooth'

SUBMIT, UNLINK, RET_SUBMIT, RET_UNLINK = 1, 2, 3, 4
EPIPE, EILSEQ, ECONNRESET = 32, 84, 104
EVENTS, DATA = 1, 2  # IN endpoints
PACKET_SIZE = {EVENTS: 16, DATA: 64}
H4_COMMAND, H4_ACL, H4_SCO, H4_EVENT = 1, 2, 3, 4
SCO = 3  # IN and OUT endpoint
# Interface 1's packet size by alternate setting; each carries SCO data packets with this much audio in 3 ms
SCO_PACKET_SIZE = [0, 9, 17, 25, 33, 49]
SCO_AUDIO = {1: 24, 2: 48}
FRAME = 0.001
# SCO data kept for the system at most, in USB transfers of 3 ms
SCO_KEPT = 20

DEVICE = bytes([18, 1, 0, 2, 0xE0, 1, 1, 64]) + struct.pack('<HHH', VID, PID, 0x0100) + bytes([0, 0, 0, 1])


def _endpoint(address, kind, size, interval):
    return bytes([7, 5, address, kind]) + struct.pack('<H', size) + bytes([interval])


_INTERFACE = (bytes([9, 4, 0, 0, 3, 0xE0, 1, 1, 0]) + _endpoint(0x81, 3, 16, 1) + _endpoint(0x02, 2, 64, 0)
              + _endpoint(0x82, 2, 64, 0))
_VOICE = b''.join(bytes([9, 4, 1, alt, 2, 0xE0, 1, 1, 0]) + _endpoint(0x83, 1, size, 1) + _endpoint(0x03, 1, size, 1)
                  for alt, size in enumerate(SCO_PACKET_SIZE))


def _configuration(voice):
    body = _INTERFACE + (_VOICE if voice else b'')
    return bytes([9, 2]) + struct.pack('<H', 9 + len(body)) + bytes([2 if voice else 1, 1, 0, 0xE0, 50]) + body


def h4_length(b):
    """The length of the H4 packet `b` starts with; None: not known yet"""
    if len(b) < 5:
        return None
    if b[0] == H4_ACL:
        return 5 + (b[3] | b[4] << 8)
    if b[0] == H4_EVENT:
        return 3 + b[2]
    if b[0] == H4_SCO:
        return 4 + b[3]
    raise ValueError(f'H4 packet type {b[0]}')


def controllers():
    """The names of the system's controllers ("hci0"), without their connections"""
    try:
        return {n for n in os.listdir(CLASS_DIR) if ':' not in n}
    except FileNotFoundError:
        return set()


def _device_nodes():
    """The virtual adapters in the system's list of USB devices"""
    found = set()
    for d in os.listdir('/sys/bus/usb/devices'):
        try:
            with open(f'/sys/bus/usb/devices/{d}/idVendor') as v, open(f'/sys/bus/usb/devices/{d}/idProduct') as p:
                if (int(v.read(), 16), int(p.read(), 16)) == (VID, PID):
                    found.add(d)
        except OSError:
            pass  # an interface, or gone
    return found


class UsbAdapter:
    """Plugged in from the constructor to unplug(). `name` is the controller's name in the system, or without
    `driver` (the kernel's is not loaded) the USB device's."""

    def __init__(self, tcp_port, usb_port=0, voice=False, driver=True):
        self.usb_port = usb_port
        self.voice, self.configuration = voice, _configuration(voice)
        self.alt = 0
        self.alts = []  # alternate settings of interface 1, as selected
        self.sco_in, self.sco_out = collections.deque(), collections.deque()  # requests: seq, packet lengths, data
        self.sco_audio = b''  # from the controller, not in a USB transfer yet
        self.sco_handle = b''
        self.sco_transfers = {'in': 0, 'in empty': 0, 'out': 0, 'none waiting': 0, 'lost': 0}
        self.lose = 0  # lose two in a row of every this many IN transfers
        self.tcp = socket.create_connection(('127.0.0.1', tcp_port))
        self.tcp.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.waiting = {EVENTS: [], DATA: []}  # requests of the kernel for data to come
        self.ready = {EVENTS: [], DATA: []}    # USB packets no request has taken yet
        self.lock = threading.RLock()
        self.usb, kernel = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        listed = controllers if driver else _device_nodes
        before = listed()
        threading.Thread(target=self._quiet, args=(self._serve_usb,), daemon=True).start()
        threading.Thread(target=self._quiet, args=(self._serve_tcp,), daemon=True).start()
        if voice:
            threading.Thread(target=self._quiet, args=(self._serve_sco,), daemon=True).start()
        with kernel, open(f'{PORT_DIR}/attach', 'w') as f:
            f.write(f'{usb_port} {kernel.fileno()} 1 2')  # port, socket, device id, full speed
        deadline = time.time() + 15
        while not (new := listed() - before):
            if time.time() > deadline:
                self.unplug()
                raise RuntimeError('the kernel made no Bluetooth controller of the virtual adapter (module btusb?)')
            time.sleep(0.05)
        self.name = new.pop()

    def unplug(self):
        """As pulled out"""
        try:
            with open(f'{PORT_DIR}/detach', 'w') as f:
                f.write(str(self.usb_port))
        except OSError:
            pass  # unplugged before
        for s in (self.usb, self.tcp):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    @staticmethod
    def _quiet(serve):
        try:
            serve()
        except (EOFError, OSError):
            pass  # unplugged, or the controller is gone

    # Controller to system

    def _serve_tcp(self):
        b = b''
        while data := self.tcp.recv(65536):
            b += data
            while (n := h4_length(b)) and len(b) >= n:
                self._from_controller(b[0], b[1:n])
                b = b[n:]

    def _from_controller(self, kind, packet):
        if kind == H4_SCO:
            with self.lock:
                self.sco_handle = packet[:2]
                self.sco_audio += packet[3:]
            return
        endpoint = EVENTS if kind == H4_EVENT else DATA
        size = PACKET_SIZE[endpoint]
        with self.lock:
            self.ready[endpoint] += [packet[i:i + size] for i in range(0, len(packet), size)]
            self._deliver(endpoint)

    def _deliver(self, endpoint):
        while self.ready[endpoint] and self.waiting[endpoint]:
            self._answer(self.waiting[endpoint].pop(0), data=self.ready[endpoint].pop(0))

    # Voice, both ways: every 3 ms of the bus one request each

    def _serve_sco(self):
        due = time.monotonic()
        while self.usb.fileno() >= 0:
            due += 3 * FRAME
            time.sleep(max(0, due - time.monotonic()))
            with self.lock:
                audio = SCO_AUDIO.get(self.alt)
                if not audio:
                    self.sco_audio = b''
                    continue
                self.sco_audio = self.sco_audio[-SCO_KEPT * audio:]
                self._sco_to_system(audio)
                self._sco_from_system()

    def _sco_to_system(self, audio):
        if not self.sco_in:
            self.sco_transfers['none waiting'] += 1
            return
        seq, lengths, _ = self.sco_in.popleft()
        packet = b''
        if len(self.sco_audio) >= audio:
            packet = self.sco_handle + bytes([audio]) + self.sco_audio[:audio]
            self.sco_audio = self.sco_audio[audio:]
        packet_sent = bool(packet)
        self.sco_transfers['in' if packet else 'in empty'] += 1
        parts = []
        for length in lengths:
            parts.append(packet[:length])
            packet = packet[length:]
        status = 0
        if self.lose and packet_sent and self.sco_transfers['in'] % self.lose < 2:
            self.sco_transfers['lost'] += 1
            parts, status = [b''] * len(lengths), -EILSEQ
        self._answer_isochronous(seq, lengths, [len(p) for p in parts], b''.join(parts), status)

    def _sco_from_system(self):
        if not self.sco_out:
            return
        seq, lengths, data = self.sco_out.popleft()
        self.sco_transfers['out'] += 1
        self._answer_isochronous(seq, lengths, lengths, b'')
        # A transfer is one packet here; a whole stream need not be
        if len(data) >= 3 and len(data) == 3 + data[2]:
            self.tcp.sendall(bytes([H4_SCO]) + data)

    def _answer_isochronous(self, seq, lengths, taken, data, status=0):
        packets, offset = b'', 0
        for length, actual in zip(lengths, taken):
            packets += struct.pack('>IIIi', offset, length, actual, status)
            offset += length
        errors = len(lengths) if status else 0
        header = struct.pack('>IIIIIiiiii8x', RET_SUBMIT, seq, 0, 0, 0, 0, sum(taken), 0, len(lengths), errors)
        self.usb.sendall(header + data + packets)

    # System to controller

    def _read(self, n):
        b = b''
        while len(b) < n:
            more = self.usb.recv(n - len(b))
            if not more:
                raise EOFError
            b += more
        return b

    def _answer(self, seq, status=0, data=b'', taken=None):
        length = len(data) if taken is None else taken
        with self.lock:
            self.usb.sendall(struct.pack('>IIIIIiiiii8x', RET_SUBMIT, seq, 0, 0, 0, status, length, 0, 0, 0) + data)

    def _serve_usb(self):
        acl = b''
        while True:
            header = self._read(48)
            command, seq, _, is_in, endpoint = struct.unpack('>IIIII', header[:20])
            if command == UNLINK:
                self._unlink(seq, struct.unpack('>I', header[20:24])[0])
                continue
            length = struct.unpack('>i', header[24:28])[0]
            out = self._read(length) if not is_in and length > 0 else b''
            if endpoint == SCO:
                count = struct.unpack('>i', header[32:36])[0]
                packets = self._read(16 * count)
                lengths = [struct.unpack_from('>I', packets, 16 * i + 4)[0] for i in range(count)]
                with self.lock:
                    (self.sco_in if is_in else self.sco_out).append((seq, lengths, out))
            elif endpoint == 0:
                self._control(seq, header[40:48], out)
            elif is_in:
                with self.lock:
                    self.waiting[endpoint].append(seq)
                    self._deliver(endpoint)
            else:
                self._answer(seq, taken=len(out))
                acl += out
                while len(acl) >= 4 and len(acl) >= (n := 4 + (acl[2] | acl[3] << 8)):
                    self.tcp.sendall(bytes([H4_ACL]) + acl[:n])
                    acl = acl[n:]

    def _unlink(self, seq, request):
        with self.lock:
            found = any(request in waiting for waiting in self.waiting.values())
            for waiting in self.waiting.values():
                if request in waiting:
                    waiting.remove(request)
            for waiting in (self.sco_in, self.sco_out):
                for r in [r for r in waiting if r[0] == request]:
                    waiting.remove(r)
                    found = True
            self.usb.sendall(struct.pack('>IIIIIi24x', RET_UNLINK, seq, 0, 0, 0, -ECONNRESET if found else 0))

    def _control(self, seq, setup, out):
        kind, request, value, index, length = struct.unpack('<BBHHH', setup)
        if kind & 0x60 == 0x20 and kind & 0x80 == 0:  # class request: an HCI command
            self._answer(seq, taken=len(out))
            self.tcp.sendall(bytes([H4_COMMAND]) + out)
        elif (kind, request) == (0x80, 6):  # GET_DESCRIPTOR
            data = {1: DEVICE, 2: self.configuration}.get(value >> 8)
            self._answer(seq, data=data[:length]) if data else self._answer(seq, -EPIPE)
        elif (kind, request) == (0x80, 0):  # GET_STATUS
            self._answer(seq, data=bytes(2)[:length])
        elif kind & 0x80 == 0 and request in (1, 3, 5, 9, 11):  # features, address, configuration, interface
            if (kind, request, index) == (1, 11, 1):  # SET_INTERFACE of the voice interface
                with self.lock:
                    self.alt = value
                    self.alts.append(value)
            self._answer(seq)
        else:
            self._answer(seq, -EPIPE)
