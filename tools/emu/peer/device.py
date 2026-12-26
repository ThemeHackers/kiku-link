"""The Bluetooth side of the debug peer: a keyboard and mouse (classic and LE),
a file transfer counterpart and the PC's side of an LE keyboard (central.py)
on one Bumble device, run by commands.

Only open_virtual() and open_adapter() differ between the virtual link, a
real adapter and BlueCaster's virtual controller; everything after them is
the same code.
"""

import asyncio
import base64
import contextlib
import dataclasses
import hashlib
import inspect
import os
import random

from bumble import crypto, hci, rfcomm
from bumble import hid as bumble_hid
from bumble.core import (
    BT_BR_EDR_TRANSPORT,
    BT_HUMAN_INTERFACE_DEVICE_SERVICE,
    BT_L2CAP_PROTOCOL_ID,
    BT_OBEX_OBJECT_PUSH_SERVICE,
    BT_OBEX_PROTOCOL_ID,
    BT_RFCOMM_PROTOCOL_ID,
    AdvertisingData,
)
from bumble.device import Device
from bumble.host import Host
from bumble.keys import JsonKeyStore, MemoryKeyStore
from bumble.pairing import PairingConfig, PairingDelegate
from bumble.sdp import (
    SDP_BLUETOOTH_PROFILE_DESCRIPTOR_LIST_ATTRIBUTE_ID,
    SDP_BROWSE_GROUP_LIST_ATTRIBUTE_ID,
    SDP_PROTOCOL_DESCRIPTOR_LIST_ATTRIBUTE_ID,
    SDP_PUBLIC_BROWSE_ROOT,
    SDP_SERVICE_CLASS_ID_LIST_ATTRIBUTE_ID,
    SDP_SERVICE_RECORD_HANDLE_ATTRIBUTE_ID,
    DataElement,
    ServiceAttribute,
)
from bumble.transport import open_transport
from bumble.transport.common import AsyncPipeSink

from emu_hid import HID_CLASS_OF_DEVICE, HID_RECORD_HANDLE, add_hid_service, hid_sdp_records
from emu_hid_le import REPORT_IDS, AcceptListController, advertising_data, hid_service
from emu_sink import BLUECASTER_ADDRESS, DUAL_MODE_FEATURES
from le_audio.controller import LeEmuController, LeLocalLink, PacketLoggerSnooper

from . import usbip
from .central import Central
from .control import CommandError
from .keys import InputState
from .obex import DEFAULT_MAX_PACKET, MIN_PACKET, Inbox, ObexClient, ObexError, ObexServer

PEER_ADDRESS = '00:A2:D0:00:00:20'
PEER_NAME = 'BlueCaster Debug Peer'
OPP_RECORD_HANDLE = 0x00010003
OBJECT_TRANSFER = 0x100000      # service class bit of the class of device
SUPPORTED_FORMATS = 0x0303
DEFAULT_MAX_SIZE = 64 << 20
DEFAULT_GAP_S = 0.02
CHANNEL_TIMEOUT_S = 10
STATIC_ADDRESS = 'F0:A2:D0:00:00:21'      # the LE address with le_address "static"
PRIVACY_KEY = bytes(range(0x21, 0x31))
HID_PSMS = {bumble_hid.HID_CONTROL_PSM: 'control', bumble_hid.HID_INTERRUPT_PSM: 'interrupt'}


@dataclasses.dataclass
class Adapter:
    host: Host
    # The address of the PC under test, when the transport knows it
    pc_address: str | None = None
    # Waits until that PC takes connections
    wait_for_pc: object = None
    # BlueCaster's virtual controller: the peer stands in for Windows
    stand_in: bool = False


async def open_virtual(port, address=PEER_ADDRESS):
    """A virtual link: the peer's own controller, and one for the PC under
    test, served as H4 over TCP (bluecaster-core --hci-tcp)"""
    link = LeLocalLink()
    transport = await open_transport(f'tcp-server:127.0.0.1:{port}')
    pc = AcceptListController('BlueCaster', host_source=transport.source, host_sink=transport.sink, link=link,
                              public_address=BLUECASTER_ADDRESS)
    peer = LeEmuController('PEER', link=link, public_address=address)
    pc.lmp_features = peer.lmp_features = DUAL_MODE_FEATURES

    async def wait_for_pc(timeout):
        # Its stack is up once it turned page scan on
        deadline = asyncio.get_running_loop().time() + timeout
        while not pc.classic_scan_enable & 0x02:
            if asyncio.get_running_loop().time() > deadline:
                raise CommandError(f'the PC took no connections in {timeout} s')
            await asyncio.sleep(0.05)
    return Adapter(Host(peer, AsyncPipeSink(peer)), BLUECASTER_ADDRESS, wait_for_pc)


async def open_adapter(spec):
    """A controller behind any Bumble transport: "usb:0", or
    "tcp-client:127.0.0.1:<port>" for the other end of a virtual peer's link.
    "usbip:127.0.0.1:<port>" is the virtual controller BlueCaster shares its
    adapter through: this peer then stands in for Windows"""
    if spec.startswith('usbip:'):
        host, _, port = spec[len('usbip:'):].rpartition(':')
        controller = await usbip.attach(host or '127.0.0.1', int(port))
        return Adapter(Host(controller, controller), stand_in=True)
    transport = await open_transport(spec)
    return Adapter(Host(transport.source, transport.sink))


def opp_sdp_records(channel):
    u16 = DataElement.unsigned_integer_16
    return [
        ServiceAttribute(SDP_SERVICE_RECORD_HANDLE_ATTRIBUTE_ID, DataElement.unsigned_integer_32(OPP_RECORD_HANDLE)),
        ServiceAttribute(SDP_SERVICE_CLASS_ID_LIST_ATTRIBUTE_ID,
                         DataElement.sequence([DataElement.uuid(BT_OBEX_OBJECT_PUSH_SERVICE)])),
        ServiceAttribute(SDP_PROTOCOL_DESCRIPTOR_LIST_ATTRIBUTE_ID, DataElement.sequence([
            DataElement.sequence([DataElement.uuid(BT_L2CAP_PROTOCOL_ID)]),
            DataElement.sequence([DataElement.uuid(BT_RFCOMM_PROTOCOL_ID), DataElement.unsigned_integer_8(channel)]),
            DataElement.sequence([DataElement.uuid(BT_OBEX_PROTOCOL_ID)]),
        ])),
        ServiceAttribute(SDP_BROWSE_GROUP_LIST_ATTRIBUTE_ID,
                         DataElement.sequence([DataElement.uuid(SDP_PUBLIC_BROWSE_ROOT)])),
        ServiceAttribute(SDP_BLUETOOTH_PROFILE_DESCRIPTOR_LIST_ATTRIBUTE_ID, DataElement.sequence([
            DataElement.sequence([DataElement.uuid(BT_OBEX_OBJECT_PUSH_SERVICE), u16(0x0100)])])),
        ServiceAttribute(0x0100, DataElement.text_string(b'BlueCaster Debug Object Push')),
        # Any type of object
        ServiceAttribute(SUPPORTED_FORMATS, DataElement.sequence([DataElement.unsigned_integer_8(0xFF)])),
    ]


def address_of(connection):
    return connection.peer_address.to_string(False)


def transport_of(connection):
    return 'classic' if connection.transport == BT_BR_EDR_TRANSPORT else 'le'


async def quietly(awaitable, timeout=5):
    """Part of closing something the other side may have closed already"""
    with contextlib.suppress(Exception, asyncio.CancelledError):
        await asyncio.wait_for(awaitable, timeout)


class ClassicHid:
    """The keyboard and mouse over classic Bluetooth"""

    def __init__(self, peer):
        self.peer, self.active, self.input = peer, False, InputState()
        self.hid = self.servers = None

    @property
    def ready(self):
        return self.hid is not None and self.hid.l2cap_intr_channel is not None

    async def start(self):
        device = self.peer.device
        if self.hid is None:
            self.hid = add_hid_service(device, lambda report: self.peer.output_report('hid', report))
            self.hid.on_interrupt_open = self._opened
            servers = device.l2cap_channel_manager.servers
            self.servers = {psm: servers[psm] for psm in HID_PSMS}
        else:
            device.sdp_service_records[HID_RECORD_HANDLE] = hid_sdp_records(HID_RECORD_HANDLE)
            device.l2cap_channel_manager.servers.update(self.servers)

    async def stop(self):
        await self.close()
        self.peer.device.sdp_service_records.pop(HID_RECORD_HANDLE, None)
        for server in self.servers.values():
            server.close()

    def _opened(self):
        self.peer.record.event('ready', role='hid')

    def link_down(self):
        self.input.clear()
        if self.hid is not None:
            # Channels the peer opened itself do not tell that they closed
            self.hid.l2cap_ctrl_channel = self.hid.l2cap_intr_channel = None

    async def close(self):
        """The HID channels closed in the profile's order"""
        self.input.clear()
        if self.hid.l2cap_intr_channel is not None:
            await quietly(self.hid.disconnect_interrupt_channel())
        if self.hid.l2cap_ctrl_channel is not None:
            await quietly(self.hid.disconnect_control_channel())

    async def open(self, connection):
        self.hid.connection = connection
        for name, channel, connect in (
                ('control', self.hid.l2cap_ctrl_channel, self.hid.connect_control_channel),
                ('interrupt', self.hid.l2cap_intr_channel, self.hid.connect_interrupt_channel)):
            if channel is not None:
                continue
            try:
                # Bumble misses the refusal of a host that leaves out the channel
                await asyncio.wait_for(connect(), CHANNEL_TIMEOUT_S)
            except asyncio.CancelledError:
                raise CommandError(f'the {name} channel failed: the link went down') from None
            except asyncio.TimeoutError:
                raise CommandError(f'the {name} channel was not opened in {CHANNEL_TIMEOUT_S} s') from None
            except Exception as e:
                raise CommandError(f'the {name} channel was refused ({e})') from None
        self._opened()

    async def send(self, report):
        self.hid.send_data(report)


class LeHid:
    """The keyboard and mouse over Bluetooth LE (HID over GATT)"""

    def __init__(self, peer):
        self.peer, self.active, self.input = peer, False, InputState()
        self.reports, self.connection, self.subscribed = {}, None, set()
        self.address_kind = 'public'
        self.private_addresses = 0      # how many it has used

    @property
    def next_private_address(self):
        """The "private" address it advertises with next"""
        prand = (0x400001 + self.private_addresses).to_bytes(3, 'little')
        return hci.Address(crypto.ah(PRIVACY_KEY, prand) + prand, hci.Address.RANDOM_DEVICE_ADDRESS)

    @property
    def ready(self):
        return self.connection is not None and self.subscribed == set(REPORT_IDS)

    async def start(self):
        if not self.reports:
            self.peer.device.add_service(
                hid_service(self.reports, lambda report: self.peer.output_report('hogp', report)))
            for report_id, c in self.reports.items():
                c.on('subscription', self._on_subscription(report_id))
        if self.connection is None:
            await self.advertise()

    def _on_subscription(self, report_id):
        def handler(connection, notify, _indicate):
            before = self.ready
            self.connection = connection
            (self.subscribed.add if notify else self.subscribed.discard)(report_id)
            if self.ready and not before:
                self.peer.record.event('ready', role='hogp')
        return handler

    async def advertise(self):
        device = self.peer.device
        await quietly(device.stop_advertising())   # what the last connection left
        own = hci.OwnAddressType.PUBLIC
        if self.address_kind != 'public':
            # "private": another one each time, as devices with privacy do
            address = hci.Address(STATIC_ADDRESS) if self.address_kind == 'static' else self.next_private_address
            self.private_addresses += self.address_kind == 'private'
            device.random_address, own = address, hci.OwnAddressType.RANDOM
            if self.address_kind == 'static':
                device.static_address = address
            await device.send_sync_command(hci.HCI_LE_Set_Random_Address_Command(random_address=address))
        await device.start_advertising(own_address_type=own,
                                       advertising_data=advertising_data('BC Debug Peer'), auto_restart=False)

    async def stop(self):
        await quietly(self.peer.device.stop_advertising())
        if self.connection is not None:
            await quietly(self.connection.disconnect())

    def link_down(self):
        self.input.clear()
        self.connection, self.subscribed = None, set()

    async def close(self):
        self.input.clear()

    async def send(self, report):
        if report[0] not in self.reports:
            raise CommandError(f'no input report {report[0]}')
        await self.peer.device.notify_subscriber(self.connection, self.reports[report[0]], report[1:])


class DebugPeer(Central):
    """Each cmd_ method is a command: its arguments are the JSON object's, its
    first docstring line is what `help` says"""

    def __init__(self, adapter, record, files, capture=None, keys=None, trace=None):
        self.adapter, self.record, self.trace = adapter, record, trace
        self.files = os.path.realpath(files)
        if capture:
            adapter.host.snooper = PacketLoggerSnooper(capture)
        d = self.device = Device(name=PEER_NAME, host=adapter.host)
        d.classic_enabled = d.le_enabled = True
        d.irk = PRIVACY_KEY
        d.class_of_device = HID_CLASS_OF_DEVICE | OBJECT_TRANSFER
        d.keystore = JsonKeyStore(None, keys) if keys else MemoryKeyStore()
        # Bonded with Just Works, as a mouse without display or keys pairs
        d.pairing_config_factory = lambda connection: PairingConfig(
            sc=True, mitm=False, bonding=True,
            identity_address_type=hci.Address.RANDOM_DEVICE_ADDRESS if self.roles['hogp'].address_kind == 'static'
            else hci.Address.PUBLIC_DEVICE_ADDRESS,
            delegate=PairingDelegate(io_capability=PairingDelegate.IoCapability.NO_OUTPUT_NO_INPUT))
        d.on('connection', self._on_connection)
        self.roles = {'hid': ClassicHid(self), 'hogp': LeHid(self)}
        self.rfcomm = self.serving = self.inbox = None
        self.input_lock, self.push_lock = asyncio.Lock(), asyncio.Lock()
        self.crowd = None       # the task of the command of that name
        self.stay_away = False
        self.scans = None       # (connectable, discoverable) as set_scan has it
        self.finished = asyncio.Event()

    async def start(self):
        os.makedirs(self.files, exist_ok=True)
        await self.device.power_on()

    @property
    def address(self):
        return self.device.public_address.to_string(False)

    # What happens on the link

    def _on_connection(self, connection):
        connection.link_address = address_of(connection)
        about = {'address': connection.link_address, 'transport': transport_of(connection)}
        self.record.event('connected', **about)
        role = self.roles['hid' if about['transport'] == 'classic' else 'hogp']
        if about['transport'] == 'le':
            if connection.role == hci.Role.CENTRAL:
                role = None         # the PC's side of an LE device
            else:
                role.connection = connection

        def on_disconnection(reason):
            if role is not None:
                role.link_down()
            if self.hid_host is not None and about['transport'] == 'classic':
                self.hid_host.l2cap_ctrl_channel = self.hid_host.l2cap_intr_channel = None
            self.record.event('disconnected', **about, reason=f'0x{reason:02X}')
            if role is self.roles['hogp'] and role.active and not self.stay_away:
                asyncio.ensure_future(quietly(role.advertise()))

        def paired(*_):
            self.record.event('paired', **about)

        def pairing_failed(reason):
            self.record.event('pairing_failed', **about, reason=str(reason))

        connection.on('disconnection', on_disconnection)
        connection.on('connection_encryption_change',
                      lambda: self.record.event('encrypted', **about, on=bool(connection.is_encrypted)))
        for event in ('pairing', 'classic_pairing'):
            connection.on(event, paired)
        for event in ('pairing_failure', 'classic_pairing_failure'):
            connection.on(event, pairing_failed)

    def output_report(self, role, report):
        lights = {}
        if len(report) == 2 and report[0] == 1:
            names = ('num_lock', 'caps_lock', 'scroll_lock', 'compose', 'kana')
            lights = {'lights': [n for i, n in enumerate(names) if report[1] >> i & 1]}
        self.record.event('output_report', 'received', role=role, hex=report.hex(' '), **lights)

    # Commands

    async def run(self, cmd, arguments):
        method = getattr(self, f'cmd_{cmd}', None) if isinstance(cmd, str) else None
        if method is None:
            raise CommandError(f'no command {cmd!r} (try "help")')
        try:
            inspect.signature(method).bind(**arguments)
        except TypeError as e:
            raise CommandError(str(e)) from None
        try:
            return await method(**arguments)
        except (ValueError, TypeError, OSError, ObexError, asyncio.TimeoutError) as e:
            raise CommandError(str(e) or type(e).__name__) from None

    async def cmd_help(self):
        """The commands with their arguments"""
        return {name[4:]: {'arguments': str(inspect.signature(method)), 'does': method.__doc__.splitlines()[0]}
                for name, method in inspect.getmembers(self, inspect.ismethod) if name.startswith('cmd_')}

    async def cmd_state(self):
        """What runs, what is connected and what is held down"""
        return {
            'address': self.address, 'pc_address': self.adapter.pc_address,
            'roles': {name: {'active': r.active, 'ready': r.ready, 'held': r.input.held()}
                      for name, r in self.roles.items()},
            'links': [{'address': address_of(c), 'transport': transport_of(c), 'encrypted': bool(c.is_encrypted)}
                      for c in self.device.connections.values()],
            'serving': self.serving, 'files': len(self.inbox.files) if self.inbox else 0,
            'private_address': self.roles['hogp'].next_private_address.to_string(False),
            'last_seq': self.record.seq,
        }

    def _role(self, role):
        if role not in self.roles:
            raise CommandError(f'role must be one of {", ".join(self.roles)}, not {role!r}')
        return self.roles[role]

    async def cmd_start_role(self, role, le_address='public'):
        """Becomes a keyboard and mouse: "hid" (classic) or "hogp" (LE)"""
        r = self._role(role)
        if le_address not in ('public', 'static', 'private'):
            raise CommandError('le_address must be public, static or private')
        if role == 'hogp' and not r.active:
            r.address_kind = le_address
        self.stay_away = False
        if not r.active:
            await r.start()
            r.active = True
        elif role == 'hogp' and r.connection is None:
            await r.advertise()
        await self._update_scan()
        address = self.address
        if role == 'hogp' and r.address_kind != 'public':
            address = self.device.random_address.to_string(False)
        return {'role': role, 'address': address}

    async def cmd_crowd(self, devices=200, seconds=5):
        """Advertises as that many LE devices in turn, as fast as it can, and tells with the event crowd_done"""
        if self.roles['hogp'].active:
            raise CommandError('stop the role hogp first')
        d = self.device
        await quietly(d.stop_advertising())

        async def advertise():
            loop = asyncio.get_running_loop()
            sent, until = 0, loop.time() + seconds
            await d.send_sync_command(hci.HCI_LE_Set_Advertising_Parameters_Command(
                advertising_interval_min=0x4000, advertising_interval_max=0x4000,
                advertising_type=hci.HCI_LE_Set_Advertising_Parameters_Command.AdvertisingType.ADV_IND,
                own_address_type=hci.OwnAddressType.RANDOM, peer_address_type=0, peer_address=hci.Address.ANY,
                advertising_channel_map=7, advertising_filter_policy=0))
            await d.send_sync_command(hci.HCI_LE_Set_Advertising_Data_Command(advertising_data=b'\x02\x01\x06'))
            while loop.time() < until:
                address = hci.Address((sent % devices).to_bytes(5, 'little') + b'\xC1', hci.Address.RANDOM_DEVICE_ADDRESS)
                await d.send_sync_command(hci.HCI_LE_Set_Random_Address_Command(random_address=address))
                await d.send_sync_command(hci.HCI_LE_Set_Advertising_Enable_Command(advertising_enable=1))
                await d.send_sync_command(hci.HCI_LE_Set_Advertising_Enable_Command(advertising_enable=0))
                sent += 1
            self.record.event('crowd_done', devices=devices, advertisements=sent)
        self.crowd = asyncio.ensure_future(advertise())
        return {'devices': devices}

    async def cmd_stop_role(self, role):
        """Stops being one, and closes its channels or link"""
        r = self._role(role)
        if r.active:
            r.active = False
            await r.stop()
            await self._update_scan()
        return {'role': role}

    async def _update_scan(self):
        on = not self.stay_away and (self.roles['hid'].active or self.serving is not None)
        connectable, discoverable = self.scans or (on, on)
        services = ([BT_HUMAN_INTERFACE_DEVICE_SERVICE] if self.roles['hid'].active else []) + (
            [BT_OBEX_OBJECT_PUSH_SERVICE] if self.serving is not None else [])
        self.device.inquiry_response = bytes(AdvertisingData(
            [(AdvertisingData.COMPLETE_LOCAL_NAME, PEER_NAME.encode())]
            + [(AdvertisingData.COMPLETE_LIST_OF_16_BIT_SERVICE_CLASS_UUIDS, b''.join(s.to_bytes() for s in services))
               for _ in services[:1]])).ljust(240, b'\0')
        await self.device.set_discoverable(discoverable)
        await self.device.set_connectable(connectable)

    async def cmd_set_scan(self, connectable=None, discoverable=None):
        """Takes classic connections, and can be found by an inquiry; nothing given: while a role or serve needs it"""
        if (connectable is None) != (discoverable is None):
            raise CommandError('give both, or none')
        self.scans = None if connectable is None else (bool(connectable), bool(discoverable))
        await self._update_scan()
        return {'connectable': self.device.connectable, 'discoverable': self.device.discoverable}

    def _classic_link(self, address):
        if address is None:
            raise CommandError('the address of the other device is needed')
        return self.device.find_connection_by_bd_addr(
            hci.Address(address, hci.Address.PUBLIC_DEVICE_ADDRESS), BT_BR_EDR_TRANSPORT)

    async def _connect(self, address, wait):
        """(connection, whether it is a new one)"""
        address = address or self.adapter.pc_address
        connection = self._classic_link(address)
        if connection is not None:
            return connection, False
        if self.adapter.wait_for_pc and address == self.adapter.pc_address:
            await self.adapter.wait_for_pc(wait)
        try:
            return await self.device.connect(hci.Address(address, hci.Address.PUBLIC_DEVICE_ADDRESS),
                                             transport=BT_BR_EDR_TRANSPORT, timeout=wait), True
        except Exception as e:
            raise CommandError(f'no connection to {address} ({str(e) or type(e).__name__})') from None

    @staticmethod
    async def _encrypt(connection):
        if not connection.is_encrypted:
            await asyncio.wait_for(connection.authenticate(), 30)
            await asyncio.wait_for(connection.encrypt(), 10)

    async def cmd_connect(self, address=None, encrypt=False, connect_timeout=20):
        """Connects the classic keyboard and mouse to a PC, as one that wakes up"""
        role = self.roles['hid']
        if not role.active:
            raise CommandError('start the role "hid" first (an LE keyboard waits for the PC to connect)')
        connection, _ = await self._connect(address, connect_timeout)
        if encrypt:
            await self._encrypt(connection)
        await role.open(connection)
        return {'address': address_of(connection)}

    def _links(self, address, transport):
        links = [c for c in self.device.connections.values()
                 if address in (None, address_of(c)) and transport in (None, transport_of(c))]
        if not links:
            raise CommandError('no such link')
        return links

    async def cmd_disconnect(self, address=None, transport=None, may_be_gone=False):
        """Closes the channels, then the link (default: every link)"""
        if may_be_gone and not self.device.connections:
            return {'links': 0}
        links = self._links(address, transport)
        for c in links:
            role = self.roles['hid' if transport_of(c) == 'classic' else 'hogp']
            if role.active and role.ready:
                await role.close()
            await quietly(c.disconnect())
        return {'links': len(links)}

    async def cmd_drop(self, address=None, transport=None, stay_away=False):
        """Ends the link at once with keys still held, as a device switched off"""
        links = self._links(address, transport)
        if stay_away:
            self.stay_away = True
            await self._update_scan()
        for c in links:
            await quietly(c.disconnect(hci.HCI_REMOTE_DEVICE_TERMINATED_CONNECTION_DUE_TO_POWER_OFF_ERROR))
        return {'links': len(links)}

    async def _input(self, role, gap, make):
        """Sends the reports make(InputState) returns, one every `gap` seconds"""
        async with self.input_lock:   # one action after the other, in the order they came
            if role is None:
                active = [n for n, r in self.roles.items() if r.active]
                ready = [n for n in active if self.roles[n].ready]
                if len(ready or active) != 1:
                    raise CommandError('say which role: "hid" or "hogp"' if active else 'no role is started')
                role = (ready or active)[0]
            r = self._role(role)
            if not r.ready:
                raise CommandError(f'{role} is not ready: no PC listens to its reports yet')
            reports = make(r.input)
            for n, report in enumerate(reports):
                if not r.ready:
                    raise CommandError(f'the link went down after {n} of {len(reports)} reports')
                await r.send(report)
                self.record.add('sent', 'input_report', role=role, hex=report.hex(' '))
                await asyncio.sleep(gap)
            return {'role': role, 'reports': [report.hex(' ') for report in reports]}

    async def cmd_type(self, text=None, keys=None, role=None, gap=DEFAULT_GAP_S):
        """Presses and releases each character of a text, or each key of a list"""
        if (text is None) == (keys is None):
            raise CommandError('give either text or keys')
        return await self._input(role, gap, lambda i: i.type(text if keys is None else keys))

    async def cmd_key_down(self, key, role=None):
        """Presses a key and holds it"""
        return await self._input(role, 0, lambda i: i.key_down(key))

    async def cmd_key_up(self, key=None, role=None):
        """Releases a key (default: all of them)"""
        return await self._input(role, 0, lambda i: i.key_up(key))

    async def cmd_mouse_move(self, dx=0, dy=0, steps=1, role=None, gap=DEFAULT_GAP_S):
        """Moves the pointer, in one report or spread over several"""
        return await self._input(role, gap, lambda i: i.move(dx, dy, steps))

    async def cmd_mouse_button(self, button='left', action='click', role=None, gap=DEFAULT_GAP_S):
        """A mouse button: click, down or up"""
        return await self._input(role, gap, lambda i: i.button(button, action))

    async def cmd_mouse_wheel(self, delta, role=None):
        """Turns the wheel, positive away from the user"""
        return await self._input(role, 0, lambda i: i.wheel(delta))

    async def cmd_consumer(self, key, action='click', role=None, gap=DEFAULT_GAP_S):
        """A media key: volume_up, volume_down, mute or play_pause"""
        return await self._input(role, gap, lambda i: i.consumer(key, action))

    async def cmd_report(self, hex, role=None):
        """Sends an input report as given in hex, report ID first"""
        data = bytes.fromhex(hex)
        if not data:
            raise CommandError('the report is empty')
        return await self._input(role, 0, lambda i: [data])

    async def cmd_log(self, since=0, dir=None, kind=None, limit=None):
        """Everything sent, received and noticed after entry `since`"""
        return {'entries': self.record.select(since, dir, kind, limit), 'last_seq': self.record.seq}

    async def cmd_received(self, since=0):
        """Only what the peer received"""
        return await self.cmd_log(since, 'received')

    # File transfer

    def _inside(self, path):
        """A path below the --files directory"""
        full = os.path.realpath(os.path.join(self.files, path))
        if os.path.normcase(os.path.commonpath([full, self.files])) != os.path.normcase(self.files):
            raise CommandError('the path is outside the --files directory')
        return full

    async def cmd_serve(self, dir='received', max_size=DEFAULT_MAX_SIZE, max_packet=DEFAULT_MAX_PACKET):
        """Receives files (Object Push) into a directory below --files"""
        if not MIN_PACKET <= max_packet <= 0xFFFF:
            raise CommandError(f'max_packet must be from {MIN_PACKET} to 65535')
        if self.serving is not None:
            await self.cmd_stop_serve()
        self.inbox = Inbox(self._inside(dir), max_size)
        if self.rfcomm is None:
            self.rfcomm = rfcomm.Server(self.device)
        inbox = self.inbox

        def accept(dlc):
            about = {'address': address_of(dlc.multiplexer.l2cap_channel.connection)}

            def event(kind, **fields):
                self.record.event(kind, 'received', **about, **fields)
            session = ObexServer(inbox, dlc.write, event, max_packet)

            def feed(data):
                session.feed(data)
                if session.closed:
                    dlc.sink = lambda _data: None
                    asyncio.ensure_future(quietly(dlc.disconnect()))
            dlc.on('close', session.close)
            dlc.sink = feed
        channel = self.rfcomm.listen(accept)
        self.device.sdp_service_records[OPP_RECORD_HANDLE] = opp_sdp_records(channel)
        self.serving = {'dir': inbox.directory, 'max_size': max_size, 'max_packet': max_packet, 'channel': channel}
        self.stay_away = False
        await self._update_scan()
        return {**self.serving, 'address': self.address}

    async def cmd_stop_serve(self):
        """Takes no more files"""
        if self.serving is not None:
            self.device.sdp_service_records.pop(OPP_RECORD_HANDLE, None)
            self.rfcomm.acceptors.pop(self.serving['channel'], None)
            self.rfcomm.dlc_configs.pop(self.serving['channel'], None)
            self.serving = None
            await self._update_scan()
        return {}

    async def cmd_files(self):
        """The files received since the last serve, with size and SHA-256"""
        return {'files': self.inbox.files if self.inbox else []}

    def _content(self, path, text, base64_data, size):
        if [path, text, base64_data, size].count(None) != 3:
            raise CommandError('give one of path, text, base64 and size')
        if path is not None:
            with open(self._inside(path), 'rb') as f:
                return f.read()
        if text is not None:
            return text.encode()
        if base64_data is not None:
            return base64.b64decode(base64_data, validate=True)
        if not 0 <= size <= DEFAULT_MAX_SIZE:
            raise CommandError(f'size must be from 0 to {DEFAULT_MAX_SIZE}')
        return random.Random(size).randbytes(size)   # the same bytes every time

    async def cmd_push(self, address=None, name=None, path=None, text=None, base64=None, size=None, type=None,
                       abort_after=None, max_packet=DEFAULT_MAX_PACKET, encrypt=True, channel=None, connect_timeout=20):
        """Sends a file (Object Push): one below --files, a text, or made-up data"""
        data = self._content(path, text, base64, size)
        name = name or (os.path.basename(path) if path else 'debug-peer.bin')
        if not MIN_PACKET <= max_packet <= 0xFFFF:
            raise CommandError(f'max_packet must be from {MIN_PACKET} to 65535')
        about = {'name': name, 'size': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
        async with self.push_lock:
            connection, new = await self._connect(address, connect_timeout)
            about['address'] = address_of(connection)
            started = asyncio.get_running_loop().time()
            client = dlc = obex = None
            try:
                if encrypt:
                    await self._encrypt(connection)
                if channel is None:
                    channel = await asyncio.wait_for(
                        rfcomm.find_rfcomm_channel_with_uuid(connection, BT_OBEX_OBJECT_PUSH_SERVICE), 20)
                    if channel is None:
                        raise CommandError('the other device does not take files (no Object Push service)')
                client = rfcomm.Client(connection)
                mux = await asyncio.wait_for(client.start(), 20)
                dlc = await asyncio.wait_for(mux.open_dlc(channel), 20)
                obex = ObexClient(dlc.write, max_packet)
                dlc.sink = obex.feed
                dlc.on('close', obex.close)
                about['packet_size'] = await obex.connect()
                about['requests'] = await obex.put(name, data, type, abort_after)
                await quietly(obex.disconnect())
            except (Exception, asyncio.CancelledError) as e:
                if self.device.connections.get(connection.handle) is not connection:
                    e = CommandError('the link went down')
                self.record.event('file_not_sent', 'sent', **about, error=str(e) or e.__class__.__name__)
                raise e
            finally:
                if dlc is not None:
                    await quietly(dlc.disconnect())
                if client is not None:
                    await quietly(client.shutdown())
                if new:
                    await quietly(connection.disconnect())
            about['seconds'] = round(asyncio.get_running_loop().time() - started, 3)
            about['aborted'] = abort_after is not None
            self.record.event('file_sent', 'sent', **about)
            return about

    async def cmd_quit(self):
        """Ends the debug peer"""
        asyncio.get_running_loop().call_later(0.1, self.finished.set)
        return {}
