"""The virtual controller BlueCaster gives Windows, used from here instead: a
USB/IP client that attaches it as Windows' driver does and carries HCI over
its USB endpoints, as a Bumble transport.

Only a debug build of bluecaster-core with --shared-radio-emu takes this
client; the device of a real adapter goes to Windows' driver alone.
"""

import asyncio
import contextlib
import struct

from bumble.transport.common import BaseSource

VIRTUAL_CONTROLLER = (0x1209, 0xBC03)
BUS_ID = b'1-1'
VERSION, REQ_IMPORT, REP_IMPORT = 0x0111, 0x8003, 0x0003
DEVICE_RECORD_LENGTH = 312
SUBMIT, RET_SUBMIT = 1, 3
OUT, IN = 0, 1
CONTROL, EVENTS, ACL = 0, 1, 2
H4_COMMAND, H4_ACL, H4_EVENT = 1, 2, 4
# Reads kept queued per IN endpoint: (length, how many). An event read is one
# interrupt packet long, so that longer events arrive in pieces, as on USB.
READS = {EVENTS: (16, 2), ACL: (1028, 2)}
SET_CONFIGURATION = bytes([0x00, 9, 1, 0, 0, 0, 0, 0])
SET_INTERFACE = bytes([0x01, 11, 0, 0, 1, 0, 0, 0])      # the voice interface, no bandwidth


class UsbIpError(Exception):
    pass


def packet_length(kind, data):
    """The length of the HCI packet `data` starts with; None: not known yet"""
    if kind == H4_EVENT:
        return 2 + data[1] if len(data) >= 2 else None
    return 4 + (data[2] | data[3] << 8) if len(data) >= 4 else None


class UsbIpController(BaseSource):
    """Both ends of the transport: a Bumble source, and the sink for the host"""

    def __init__(self, reader, writer):
        super().__init__()
        self.reader, self.writer = reader, writer
        self.source = self.sink = self
        self.sequence = 0
        self.answers = {}       # sequence number -> future (control requests)
        self.reads = {}         # sequence number -> endpoint
        self.partial = {EVENTS: b'', ACL: b''}
        self.failed = None
        self.task = None

    async def start(self):
        self.writer.write(struct.pack('>HHI32s', VERSION, REQ_IMPORT, 0, BUS_ID))
        version, code, status = struct.unpack('>HHI', await self.reader.readexactly(8))
        if (version, code) != (VERSION, REP_IMPORT) or status:
            raise UsbIpError('the virtual controller was refused (another client has it, or this is not '
                             'bluecaster-core --shared-radio-emu)')
        await self.reader.readexactly(DEVICE_RECORD_LENGTH)
        self.task = asyncio.ensure_future(self._receive())
        # As Windows enumerates it
        device = await self._get_descriptor(1, 18)
        if struct.unpack_from('<HH', device, 8) != VIRTUAL_CONTROLLER:
            raise UsbIpError('this is not the virtual controller')
        total = struct.unpack_from('<H', await self._get_descriptor(2, 9), 2)[0]
        await self._get_descriptor(2, total)
        await self._control(SET_CONFIGURATION)
        await self._control(SET_INTERFACE)
        for endpoint, (_, count) in READS.items():
            for _ in range(count):
                self._read(endpoint)

    def _submit(self, direction, endpoint, length, setup=bytes(8), data=b''):
        self.sequence += 1
        self.writer.write(struct.pack('>10I', SUBMIT, self.sequence, 0, direction, endpoint, 0, length, 0, 0, 0)
                          + setup + data)
        return self.sequence

    def _read(self, endpoint):
        self.reads[self._submit(IN, endpoint, READS[endpoint][0])] = endpoint

    async def _control(self, setup, direction=OUT, length=0):
        answer = asyncio.get_running_loop().create_future()
        self.answers[self._submit(direction, CONTROL, length, setup)] = answer
        return await asyncio.wait_for(answer, 10)

    async def _get_descriptor(self, kind, length):
        return await self._control(struct.pack('<BBHHH', 0x80, 6, kind << 8, 0, length), IN, length)

    async def _receive(self):
        try:
            while True:
                command, sequence, _, _, _, status, length, *_ = struct.unpack(
                    '>5IiI5I', await self.reader.readexactly(48))
                if command != RET_SUBMIT:
                    raise UsbIpError(f'unexpected answer {command}')
                endpoint = self.reads.pop(sequence, None)
                answer = self.answers.pop(sequence, None)
                # Only reads have data: the length of a write is what was taken
                reads = endpoint is not None or (answer is not None and not answer.done())
                data = b''
                if reads and length and not (answer is not None and status):
                    data = await self.reader.readexactly(length)
                if answer is not None:
                    if not answer.done():
                        if status:
                            answer.set_exception(UsbIpError(f'a control request failed ({status})'))
                        else:
                            answer.set_result(data)
                elif status:
                    raise UsbIpError(f'the controller refused a transfer ({status})')
                elif endpoint is not None:
                    self._read(endpoint)
                    self._arrived(endpoint, data)
        except (asyncio.IncompleteReadError, OSError, UsbIpError) as e:
            self.failed = str(e) if isinstance(e, UsbIpError) else 'BlueCaster unplugged the virtual controller'
            for answer in self.answers.values():
                if not answer.done():
                    answer.set_exception(UsbIpError(self.failed))
            if not self.terminated.done():
                self.terminated.set_result(None)
            self.writer.close()

    def _arrived(self, endpoint, data):
        kind = H4_EVENT if endpoint == EVENTS else H4_ACL
        buffer = self.partial[endpoint] + data
        while (length := packet_length(kind, buffer)) is not None and len(buffer) >= length:
            packet, buffer = buffer[:length], buffer[length:]
            if self.sink_for_packets:
                self.sink_for_packets.on_packet(bytes([kind]) + packet)
        self.partial[endpoint] = buffer

    # Bumble's source and sink

    sink_for_packets = None

    def set_packet_sink(self, sink):
        self.sink_for_packets = sink

    def on_packet(self, packet):
        if self.failed is not None:
            return
        body = packet[1:]
        if packet[0] == H4_COMMAND:
            self._submit(OUT, CONTROL, len(body), struct.pack('<BBHHH', 0x20, 0, 0, 0, len(body)), body)
        elif packet[0] == H4_ACL:
            self._submit(OUT, ACL, len(body), data=body)

    def close(self):
        if self.task:
            self.task.cancel()
        with contextlib.suppress(OSError):
            self.writer.close()


async def attach(host, port, timeout=60):
    """Attaches the virtual controller, once BlueCaster serves it"""
    deadline = asyncio.get_running_loop().time() + timeout
    while True:
        try:
            reader, writer = await asyncio.open_connection(host, port)
            break
        except OSError:
            if asyncio.get_running_loop().time() > deadline:
                raise UsbIpError(f'no virtual controller on {host}:{port} in {timeout} s') from None
            await asyncio.sleep(0.2)
    controller = UsbIpController(reader, writer)
    await asyncio.wait_for(controller.start(), timeout)
    return controller
