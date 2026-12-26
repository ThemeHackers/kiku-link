"""The PC's side of a keyboard or mouse, LE or classic: what Windows does with
one, done by the stand-in for Windows (docs/debug-peer.md). Finds the device,
connects, pairs, opens its HID service or channels and records every report
that arrives.

A mix-in of device.DebugPeer: each cmd_ method is a command.
"""

import asyncio
import contextlib
import json
import os

from bumble import hci
from bumble import hid as bumble_hid
from bumble.core import BT_LE_TRANSPORT, AdvertisingData
from bumble.device import Peer
from bumble.gatt import (
    GATT_HUMAN_INTERFACE_DEVICE_SERVICE,
    GATT_REPORT_CHARACTERISTIC,
    GATT_REPORT_MAP_CHARACTERISTIC,
    GATT_REPORT_REFERENCE_DESCRIPTOR,
)

from .control import CommandError

INPUT, OUTPUT = 1, 2                    # report types of a Report Reference
LIGHTS = ('num_lock', 'caps_lock', 'scroll_lock', 'compose', 'kana')
# LE connection parameters Windows asks for: 7.5 ms (the broker makes it 15 to 30 ms)
INTERVAL, TIMEOUT = 6, 300
# Connection Complete, Connection Request, Disconnection Complete, Encryption Change
LINK_EVENTS = ('0x03', '0x04', '0x05', '0x08')


def summary(entries):
    """Which way how many packets went, who was told of a link, and what the
    virtual controller left unanswered or refused"""
    ways, unanswered, refused, events = {}, {}, {}, {}

    def name(p):
        code = p.get('subevent') or p.get('opcode') or p.get('event') or ''
        return f'{p.get("kind", "")} {code}'.strip()

    def count(table, key):
        table[key] = table.get(key, 0) + 1
    for e in entries:
        for out in e['out']:
            count(ways, f'{e["from"]} -> {out["to"]}')
            if e['from'] == 'controller' and out.get('event') in LINK_EVENTS:
                count(events.setdefault(out['event'], {'bluecaster': 0, 'windows': 0}), out['to'])
            if out['to'] == 'windows' and e['from'] == 'windows' and out.get('status', '0x00') != '0x00':
                count(refused, f'{e.get("opcode")} status {out["status"]}')
        if e.get('virtual_controller') == 'no answer':
            count(unanswered, name(e))
    return {'packets': len(entries), 'ways': ways, 'events': events, 'unanswered': unanswered,
            'unanswered_count': sum(unanswered.values()), 'refused': refused}


def services(data):
    """The 16-bit service UUIDs of an inquiry response, in its order"""
    found = []
    for kind in (AdvertisingData.INCOMPLETE_LIST_OF_16_BIT_SERVICE_CLASS_UUIDS,
                 AdvertisingData.COMPLETE_LIST_OF_16_BIT_SERVICE_CLASS_UUIDS):
        for raw in data.get_all(kind, raw=True):
            found += [f'0x{int.from_bytes(raw[i:i + 2], "little"):04x}' for i in range(0, len(raw) - 1, 2)]
    return found


class Central:
    outputs = None      # address -> the Output Report characteristic (lights)
    trace = None        # the broker's trace file
    hid_host = None     # the HID channels to a classic keyboard

    def _le_link(self, address):
        c = next((c for c in self.device.connections.values() if c.transport == BT_LE_TRANSPORT
                  # Pairing replaces it by the identity address
                  and address in (c.link_address, c.peer_address.to_string(False))), None)
        if c is None:
            raise CommandError(f'no LE link to {address}')
        return c

    async def cmd_scan(self, seconds=3, legacy=False):
        """Lists the LE devices that advertise"""
        found = {}

        def seen(advertisement):
            data = advertisement.data
            device = found.setdefault(advertisement.address.to_string(False), {})
            device['rssi'] = advertisement.rssi
            device['address_type'] = 'public' if advertisement.address.is_public else 'random'
            device['connectable'] = advertisement.is_connectable
            for kind in (AdvertisingData.COMPLETE_LOCAL_NAME, AdvertisingData.SHORTENED_LOCAL_NAME):
                if name := data.get(kind):
                    device.setdefault('name', name)
        self.device.on('advertisement', seen)
        try:
            await self.device.start_scanning(legacy=legacy, own_address_type=hci.OwnAddressType.PUBLIC)
            await asyncio.sleep(seconds)
            await self.device.stop_scanning(legacy=legacy)
        finally:
            self.device.remove_listener('advertisement', seen)
        return {'devices': [{'address': a, **d} for a, d in sorted(found.items())]}

    async def cmd_set_resolving(self, on):
        """Has its controller recognise paired LE devices that change their address, or not (then it does so itself)"""
        self.device.address_resolution_offload = bool(on)
        await self.device.send_sync_command(
            hci.HCI_LE_Set_Address_Resolution_Enable_Command(address_resolution_enable=int(bool(on))))
        await self.device.refresh_resolving_list()
        return {'on': bool(on)}

    async def cmd_inquire(self, seconds=5):
        """Lists the classic devices that answer an inquiry"""
        found = {}

        def seen(address, class_of_device, data, rssi):
            found[address.to_string(False)] = {'class_of_device': f'0x{class_of_device:06x}', 'rssi': rssi,
                                               'name': data.get(AdvertisingData.COMPLETE_LOCAL_NAME),
                                               'services': services(data)}
        self.device.on('inquiry_result', seen)
        try:
            await self.device.start_discovery()
            await asyncio.sleep(seconds)
            # None runs at this moment when one just ended: not an error
            with contextlib.suppress(hci.HCI_Error):
                await self.device.stop_discovery()
        finally:
            self.device.remove_listener('inquiry_result', seen)
        return {'devices': [{'address': a, **d} for a, d in sorted(found.items())]}

    async def cmd_open_classic_hid(self, address, connect_timeout=20):
        """Connects to a classic keyboard or mouse, pairs, and opens its HID channels"""
        connection, _ = await self._connect(address, connect_timeout)
        try:
            await self._encrypt(connection)
        except Exception as e:
            raise CommandError(f'pairing failed ({str(e) or type(e).__name__})') from None
        name = await asyncio.wait_for(self.device.request_remote_name(connection), 10)
        if self.hid_host is None:
            self.hid_host = bumble_hid.Host(self.device)
            self.hid_host.on(bumble_hid.HID.EVENT_INTERRUPT_DATA, self._classic_report)
        self.hid_host.connection = connection
        await asyncio.wait_for(self.hid_host.connect_control_channel(), 10)
        await asyncio.wait_for(self.hid_host.connect_interrupt_channel(), 10)
        return {'encrypted': bool(connection.is_encrypted), 'name': name}

    def _classic_report(self, pdu):
        if pdu[0] == 0xA1:      # DATA | Input
            self.record.event('input_report', 'received', address=self.hid_host.connection.link_address,
                              hex=bytes(pdu[1:]).hex(' '))

    async def cmd_le_connect(self, address, accept_list=False, address_type='public', connect_timeout=20):
        """Connects to an LE device, directly or, as Windows waits for a paired one, through the accept list"""
        if address_type not in ('public', 'random'):
            raise CommandError('address_type must be public or random')
        target = hci.Address(address, hci.Address.PUBLIC_DEVICE_ADDRESS if address_type == 'public'
                             else hci.Address.RANDOM_DEVICE_ADDRESS)
        if accept_list:
            connection = await self._connect_listed(target, connect_timeout)
        else:
            try:
                connection = await self.device.connect(
                    target, transport=BT_LE_TRANSPORT, own_address_type=hci.OwnAddressType.PUBLIC,
                    timeout=connect_timeout)
            except Exception as e:
                raise CommandError(f'no connection to {address} ({str(e) or type(e).__name__})') from None
        return {'address': address, 'handle': connection.handle}

    async def _connect_listed(self, target, timeout):
        # Bumble's own connect() has no accept list: the same commands, with one
        d = self.device
        if d.is_le_connecting:
            raise CommandError('another connection is being made')
        connected = asyncio.get_running_loop().create_future()

        def on_connection(connection):
            if not connected.done():
                connected.set_result(connection)
        d.once('connection', on_connection)
        d.le_connecting, d.connect_own_address_type = True, hci.OwnAddressType.PUBLIC
        try:
            await d.send_sync_command(hci.HCI_LE_Clear_Filter_Accept_List_Command())
            await d.send_sync_command(
                hci.HCI_LE_Add_Device_To_Filter_Accept_List_Command(address_type=target.address_type, address=target))
            await d.send_async_command(hci.HCI_LE_Create_Connection_Command(
                le_scan_interval=96, le_scan_window=48, initiator_filter_policy=1, peer_address_type=0,
                peer_address=hci.Address.ANY, own_address_type=0, connection_interval_min=INTERVAL,
                connection_interval_max=INTERVAL, max_latency=0, supervision_timeout=TIMEOUT, min_ce_length=0,
                max_ce_length=0))
            return await asyncio.wait_for(asyncio.shield(connected), timeout)
        except asyncio.TimeoutError:
            await d.send_sync_command(hci.HCI_LE_Create_Connection_Cancel_Command())
            raise CommandError(f'{target.to_string(False)} did not come back in {timeout} s') from None
        except hci.HCI_Error as e:
            raise CommandError(f'the connection was refused ({e})') from None
        finally:
            d.remove_listener('connection', on_connection) if not connected.done() else None
            d.le_connecting, d.connect_own_address_type = False, None

    async def cmd_pair(self, address, pair_timeout=30):
        """Pairs with an LE device (Just Works), and encrypts the link"""
        connection = self._le_link(address)
        try:
            await asyncio.wait_for(connection.pair(), pair_timeout)
        except Exception as e:
            raise CommandError(f'pairing failed ({str(e) or type(e).__name__})') from None
        return {'encrypted': bool(connection.is_encrypted)}

    async def cmd_encrypt(self, address):
        """Encrypts the link to an LE device paired before"""
        connection = self._le_link(address)
        try:
            await asyncio.wait_for(connection.encrypt(), 20)
        except Exception as e:
            raise CommandError(f'encryption failed ({str(e) or type(e).__name__})') from None
        return {'encrypted': bool(connection.is_encrypted)}

    async def cmd_open_hid(self, address):
        """Reads the HID service of an LE device and turns on its reports"""
        connection = self._le_link(address)

        async def open_hid():
            peer = Peer(connection)
            await peer.discover_services([GATT_HUMAN_INTERFACE_DEVICE_SERVICE])
            services = peer.get_services_by_uuid(GATT_HUMAN_INTERFACE_DEVICE_SERVICE)
            if not services:
                raise CommandError('the device has no HID service')
            await services[0].discover_characteristics()
            report_map, ids = b'', []
            for c in services[0].characteristics:
                if c.uuid == GATT_REPORT_MAP_CHARACTERISTIC:
                    report_map = await c.read_value()
                elif c.uuid == GATT_REPORT_CHARACTERISTIC:
                    await c.discover_descriptors()
                    reference = c.get_descriptor(GATT_REPORT_REFERENCE_DESCRIPTOR)
                    report_id, kind = await peer.read_value(reference)
                    if kind == INPUT:
                        await c.subscribe(self._received(address, report_id))
                        ids.append(report_id)
                    elif kind == OUTPUT:
                        self.outputs = {**(self.outputs or {}), address: c}
            return {'report_map': bytes(report_map).hex(' '), 'reports': ids}
        try:
            return await asyncio.wait_for(open_hid(), 30)
        except asyncio.TimeoutError:
            raise CommandError('reading the HID service took over 30 s') from None

    def _received(self, address, report_id):
        def on_report(value):
            self.record.event('input_report', 'received', address=address,
                              hex=(bytes([report_id]) + bytes(value)).hex(' '))
        return on_report

    async def cmd_set_lights(self, address, lights):
        """Sets the lights of a keyboard, for example ["caps_lock"]"""
        self._le_link(address)
        report = (self.outputs or {}).get(address)
        if report is None:
            raise CommandError('open_hid first (or the device has no lights)')
        unknown = set(lights) - set(LIGHTS)
        if unknown:
            raise CommandError(f'no light {", ".join(sorted(unknown))}')
        value = bytes([sum(1 << i for i, name in enumerate(LIGHTS) if name in lights)])
        await report.write_value(value, with_response=True)
        return {'hex': (b'\x01' + value).hex(' ')}

    async def cmd_hci(self, hex, answer_timeout=2):
        """Sends an HCI command as given in hex (opcode first) to the virtual controller"""
        if not self.adapter.stand_in:
            raise CommandError('only for the stand-in for Windows (--transport usbip:...)')
        data = bytes.fromhex(hex)
        if len(data) < 3 or len(data) != 3 + data[2]:
            raise CommandError('expected the opcode (2 bytes), the length and the parameters')
        try:
            answer = await self.device.host.send_command(
                hci.HCI_Command.from_bytes(b'\x01' + data), response_timeout=answer_timeout)
        except asyncio.TimeoutError:
            raise CommandError(f'no answer in {answer_timeout} s') from None
        return {'event': f'0x{answer.event_code:02x}', 'hex': bytes(answer)[1:].hex(' ')}

    async def cmd_broker(self, since=0, source=None, opcode=None, limit=None, count_only=False):
        """What BlueCaster's broker did with each packet (needs --broker-trace)"""
        if self.trace is None:
            raise CommandError('start the peer with --broker-trace')
        if not os.path.exists(self.trace):
            raise CommandError('BlueCaster has written no trace yet')
        entries = []
        with open(self.trace, encoding='utf-8') as f:
            for number, line in enumerate(f, 1):
                if number > since and line.endswith('\n'):      # not one being written
                    entries.append({'seq': number, **json.loads(line)})
        last = entries[-1]['seq'] if entries else since
        entries = [e for e in entries if source in (None, e['from']) and opcode in (
            None, e.get('opcode'), *(o.get('opcode') for o in e['out']))]
        result = {**summary(entries), 'last_seq': last}
        if not count_only:
            result['entries'] = entries[-limit:] if limit else entries
        return result
