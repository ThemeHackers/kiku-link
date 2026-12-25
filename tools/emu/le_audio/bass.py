"""Auracast receiver that an assistant tells what to play (BASS).

emu_le_audio_sink.py --layout auracast --assisted N starts N of them beside
the broadcast sinks. A receiver advertises a Broadcast Audio Scan Service and
does nothing until an assistant connects, pairs and writes Add Source. Then
it looks for the advertising set named there (address and SID), syncs to its
periodic advertising and to the BIS asked for, and notifies its Broadcast
Receive State at each step. Modify Source and Remove Source take it off
again. The sync itself is BroadcastSink's (broadcast_sink.py) and logs the
same lines, with "Auracast receiver <n>" in place of "Auracast sink", and:

    Auracast receiver <n>: assistant <addr> connected
    Auracast receiver <n>: assistant <addr> disconnected
    Auracast receiver <n>: <addr> wrote <OPERATION> [PA <0|1|2>, BIS <i>, ...]
    Auracast receiver <n>: playing ended: BIS <i>: <n> SDUs of <len> octets, ...

It has one Broadcast Receive State and asks for no Broadcast_Code.
"""

import asyncio
import logging
import struct

from bumble import att, gatt, hci
from bumble.core import AdvertisingData
from bumble.device import BigSync
from bumble.profiles import bass

from .broadcast_sink import BroadcastSink
from .sink import accept_pairing

log = logging.getLogger('emu_le_audio')

SOURCE_ID = 1
OpCode = bass.ControlPointOperation.OpCode
PaState = bass.BroadcastReceiveState.PeriodicAdvertisingSyncState


class ScanService(bass.BroadcastAudioScanService):
    """Bumble's BASS server, which leaves the writes and the state to us"""

    def __init__(self, receiver):
        self.receiver = receiver
        super().__init__()
        self.broadcast_audio_scan_control_point_characteristic.permissions = (
            gatt.Characteristic.WRITEABLE | gatt.Characteristic.WRITE_REQUIRES_ENCRYPTION)
        self.broadcast_receive_state_characteristic.value = gatt.CharacteristicValue(
            read=lambda _connection: receiver.receive_state())

    def on_broadcast_audio_scan_control_point_write(self, connection, value):
        self.receiver.on_control_point(connection, value)


def bis_of(mask, available):
    """The BIS indexes of a BIS_Sync mask; "no preference": all"""
    return [i for i in available if mask == bass.SubgroupInfo.ANY_BIS or mask & (1 << (i - 1))]


class AssistedReceiver(BroadcastSink):
    def __init__(self, link, address, capture, number):
        super().__init__(link, address, capture, None)
        self.name = f'Auracast receiver {number}'
        self.source = None         # the AddSourceOperation in force
        self.masks = []            # BIS_Sync asked, per subgroup
        self.pa_wanted = False
        self.applying = asyncio.Lock()
        self.service = ScanService(self)
        accept_pairing(self.device)
        self.device.add_service(self.service)
        self.device.on('connection', self.on_connection)

    async def start(self):
        await self.device.power_on()
        self.device.on('advertisement', self.on_advertisement)
        await self.device.start_advertising(
            own_address_type=hci.OwnAddressType.PUBLIC, auto_restart=True,
            advertising_data=bytes(AdvertisingData([
                (AdvertisingData.FLAGS, bytes([0x06])),
                (AdvertisingData.SERVICE_DATA_16_BIT_UUID, bytes(gatt.GATT_BROADCAST_AUDIO_SCAN_SERVICE)),
            ])))
        log.info('%s: waiting for an assistant', self.name)

    def on_connection(self, connection):
        peer = str(connection.peer_address).split('/')[0]
        log.info('%s: assistant %s connected', self.name, peer)
        connection.on('disconnection', lambda _reason: log.info('%s: assistant %s disconnected', self.name, peer))

    # ---- what the assistant asks ----

    def on_control_point(self, connection, value):
        peer = str(connection.peer_address).split('/')[0]
        try:
            op = bass.ControlPointOperation.from_bytes(value)
        except (ValueError, IndexError, struct.error) as e:
            self.problem(f'control point write {value.hex()}: {e}')
            raise att.ATT_Error(bass.ApplicationError.OPCODE_NOT_SUPPORTED) from e
        detail = ''
        if op.op_code in (OpCode.ADD_SOURCE, OpCode.MODIFY_SOURCE):
            asked = sorted({i for g in op.subgroups for i in bis_of(g.bis_sync, range(1, 32))})
            detail = f' PA {int(op.pa_sync)}, BIS {", ".join(str(i) for i in asked) or "none"}'
        log.info('%s: %s wrote %s%s', self.name, peer, op.op_code.name, detail)
        if op.op_code in (OpCode.REMOTE_SCAN_STARTED, OpCode.REMOTE_SCAN_STOPPED):
            return
        if op.op_code == OpCode.ADD_SOURCE:
            if self.source is not None:
                self.problem('Add Source while it has a source')
            self.source = op
        elif self.source is None or op.source_id != SOURCE_ID:
            raise att.ATT_Error(bass.ApplicationError.INVALID_SOURCE_ID)
        elif op.op_code == OpCode.REMOVE_SOURCE:
            if self.pa_wanted:
                self.problem('Remove Source while it is to stay synchronized')
            self.source = None
        if op.op_code in (OpCode.ADD_SOURCE, OpCode.MODIFY_SOURCE):
            self.pa_wanted = op.pa_sync != bass.PeriodicAdvertisingSyncParams.DO_NOT_SYNCHRONIZE_TO_PA
            self.masks = [g.bis_sync for g in op.subgroups]
        asyncio.get_running_loop().create_task(self.apply())

    async def apply(self):
        """Syncs again to what is asked now"""
        async with self.applying:
            await self.leave()
            if self.source is not None and self.pa_wanted:
                await self.device.start_scanning(active=False, filter_duplicates=False)
            self.state_changed()

    async def leave(self):
        if self.big_sync is not None and self.big_sync.state == BigSync.State.ACTIVE:
            log.info('%s: playing ended: %s', self.name, self.counts_text())
            await self.big_sync.terminate()
        if self.pa_sync is not None:
            await self.pa_sync.terminate()
        if self.device.is_scanning:
            await self.device.stop_scanning()
        self.forget()

    # ---- BroadcastSink's hooks ----

    def follows(self, advertisement, _structures):
        s = self.source
        return (s is not None and self.pa_wanted and advertisement.sid == s.advertising_sid
                and bytes(advertisement.address) == bytes(s.advertiser_address))

    def wanted_bis(self):
        return [bis.index for mask, subgroup in zip(self.masks, self.base.subgroups)
                for bis in subgroup.bis if bis_of(mask, [bis.index])]

    def state_changed(self):
        state = self.service.broadcast_receive_state_characteristic
        asyncio.get_running_loop().create_task(self.device.notify_subscribers(state, self.receive_state()))

    def receive_state(self):
        """Its Broadcast Receive State; empty without a source"""
        s = self.source
        if s is None:
            return b''
        subgroups = [bass.SubgroupInfo(sum(1 << (i - 1) for i in bis_of(mask, self.playing)), b'')
                     for mask in self.masks]
        return bytes(bass.BroadcastReceiveState(
            source_id=SOURCE_ID, source_address=s.advertiser_address, source_adv_sid=s.advertising_sid,
            broadcast_id=s.broadcast_id,
            pa_sync_state=PaState.SYNCHRONIZED_TO_PA if self.pa_synced else PaState.NOT_SYNCHRONIZED_TO_PA,
            big_encryption=bass.BroadcastReceiveState.BigEncryption.NOT_ENCRYPTED, bad_code=b'',
            subgroups=subgroups))


async def start(link, address, capture, number):
    receiver = AssistedReceiver(link, address, capture, number)
    await receiver.start()
    return receiver
