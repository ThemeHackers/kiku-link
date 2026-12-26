"""Tests of the debug peer's parts that need no Bluetooth (standard library
only): python -m unittest peer.unit_tests, from tools/emu"""

import asyncio
import json
import os
import tempfile
import unittest

from . import keys, obex, scenario
from .client import matches
from .control import ControlServer, Record, check_listen


class Keys(unittest.TestCase):
    def test_text_becomes_exact_reports(self):
        reports = [r.hex() for r in keys.InputState().type('aB')]
        self.assertEqual(reports, ['010000040000000000', '010000000000000000',
                                   '010200050000000000', '010000000000000000'])

    def test_record_of_reports(self):
        s = keys.InputState()
        reports = s.type(['ctrl+shift+a', 'left', 'pause']) + s.button('left') + s.move(3, -4) + s.wheel(-1)
        self.assertEqual(keys.expected_record(reports), [
            'key 0x1d down', 'key 0x2a down', 'key 0x1e down', 'key 0x1e up', 'key 0x1d up', 'key 0x2a up',
            'key 0x4b ext down', 'key 0x4b ext up', 'vk 0x13 down', 'vk 0x13 up',
            'button Left down', 'button Left up', 'move 3 -4', 'wheel -120'])

    def test_a_held_key_stays_in_the_reports(self):
        s = keys.InputState()
        s.key_down('shift')
        self.assertEqual([r[1] for r in s.type('a') + s.button('left')], [2, 2, 1, 0])
        self.assertEqual(s.held()['modifiers'], ['shift'])
        for key in ('a', 'b', 'c', 'd', 'e', 'f'):
            s.key_down(key)
        self.assertRaises(ValueError, s.key_down, 'g')
        self.assertEqual(s.key_up()[0], bytes([1] + [0] * 8))

    def test_keys(self):
        self.assertEqual(keys.parse_key('ctrl++'), (1 | 2, 0x2E))
        self.assertEqual(keys.parse_key('0x04'), (0, 4))
        self.assertEqual(keys.parse_key(0xE5), (1 << 5, 0))
        for bad in ('', 'nokey', 'x+a', 3, True, None, 'é', '0xzz'):
            self.assertRaises(ValueError, keys.parse_key, bad)

    def test_every_key_has_a_scan_code(self):
        for name in list(keys.CHARACTERS) + list(keys.KEYS) + list(keys.MODIFIERS):
            self.assertEqual(len(keys.expected_record(keys.InputState().key_down(name))),
                             2 if keys.parse_key(name)[0] and keys.parse_key(name)[1] else 1, name)

    def test_steps_add_up(self):
        reports = keys.InputState().move(100, -7, 9)
        self.assertEqual(len(reports), 9)
        self.assertEqual(keys.merge_moves(keys.expected_record(reports)), ['move 100 -7'])
        self.assertRaises(ValueError, keys.InputState().move, 40000)


class Obex(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.events, self.answers = [], []

    def server(self, max_size=1 << 20, max_packet=1024, send=None):
        self.inbox = obex.Inbox(self.dir.name, max_size)
        return obex.ObexServer(self.inbox, send or self.answers.append,
                               lambda kind, **f: self.events.append((kind, f)), max_packet)

    def transfer(self, data, name='a.bin', server_max=1024, client_max=1024, piece=100, **kwargs):
        """The client and the server, with the stream cut into small pieces"""
        async def run():
            def pieces(feed):
                return lambda d: [asyncio.get_running_loop().call_soon(feed, d[i:i + piece])
                                  for i in range(0, len(d), piece)]
            server = self.server(max_packet=server_max)
            client = obex.ObexClient(pieces(server.feed), client_max, timeout=5)
            server.send = pieces(client.feed)
            agreed = await client.connect()
            requests = await client.put(name, data, 'text/plain', **kwargs)
            await client.disconnect()
            return agreed, requests
        return asyncio.run(run())

    def test_sizes_around_the_packet_size(self):
        for size in (0, 1, 180, 199, 200, 201, 252, 255, 5000):
            data = os.urandom(size)
            self.assertEqual(self.transfer(data, server_max=255)[0], 255)
            path = self.inbox.files[-1]['path']
            with open(path, 'rb') as f:
                self.assertEqual(f.read(), data, size)
            os.remove(path)

    def test_a_long_name_takes_a_packet_of_its_own(self):
        self.transfer(b'abc', name='n' * 118 + '.txt', client_max=255)
        self.assertEqual(self.inbox.files[0]['sent_name'], 'n' * 118 + '.txt')

    def test_abort_leaves_no_file(self):
        self.transfer(bytes(5000), abort_after=2000)
        self.assertEqual(self.events[-1][0], 'file_aborted')
        self.assertEqual(os.listdir(self.dir.name), [])

    def test_a_lost_connection_leaves_no_file(self):
        s = self.server()
        s.feed(obex.packet(obex.CONNECT, fields=b'\x10\x00\x04\x00'))
        s.feed(obex.packet(obex.PUT, obex.encode_header(obex.NAME, 'x') + obex.encode_header(obex.BODY, b'12')))
        self.assertEqual(len(os.listdir(self.dir.name)), 1)
        s.close()
        self.assertEqual(os.listdir(self.dir.name), [])

    def test_the_size_limit_holds_without_a_length(self):
        s = self.server(max_size=10)
        s.feed(obex.packet(obex.CONNECT, fields=b'\x10\x00\x04\x00'))
        s.feed(obex.packet(obex.PUT, obex.encode_header(obex.BODY, b'12345678')))
        s.feed(obex.packet(obex.PUT, obex.encode_header(obex.BODY, b'12345678')))
        self.assertEqual([a[0] for a in self.answers], [0xA0, 0x90, 0xCD])
        self.assertEqual(os.listdir(self.dir.name), [])

    def test_known_bytes(self):
        """Packets written out by hand from the specification"""
        s = self.server()
        s.feed(bytes.fromhex('80 0007 10 00 2000'))
        self.assertEqual(self.answers.pop(), bytes.fromhex('a0 0007 10 00 0400'))
        s.feed(bytes.fromhex('82 0017 01 0009 0061 0062 0000 c3 00000001 49 0006 7a 7a 7a'.replace(' ', '')))
        self.assertEqual(self.answers.pop(), bytes.fromhex('a00003'))
        self.assertEqual((self.inbox.files[0]['name'], self.inbox.files[0]['size']), ('ab', 3))
        s.feed(bytes.fromhex('810003'))
        self.assertEqual(self.answers.pop(), bytes.fromhex('a00003'))

    def test_what_is_refused(self):
        s = self.server()
        s.feed(obex.packet(obex.PUT | 0x80, obex.encode_header(obex.END_OF_BODY, b'x')))      # no Connect
        s.feed(obex.packet(obex.CONNECT, fields=b'\x10\x00\x04\x00'))
        s.feed(obex.packet(obex.PUT | 0x80, obex.encode_header(obex.NAME, 'x')))              # delete
        s.feed(obex.packet(obex.GET | 0x80))
        self.assertEqual([a[0] for a in self.answers], [0xC0, 0xA0, 0xC3, 0xD1])
        for bad in (b'\x80\x00\x02', b'\x82\xff\xff', obex.packet(obex.PUT, b'\x01\x00\x02'),
                    obex.packet(obex.PUT, b'\x48\x00\x09a'), obex.packet(obex.PUT, b'\xc3\x00')):
            s = self.server()
            s.connected = True
            s.feed(bad)
            self.assertTrue(s.closed, bad)
        self.assertEqual(os.listdir(self.dir.name), [])

    def test_names(self):
        for given, expected in (
                ('a.txt', 'a.txt'), ('../../a.txt', 'a.txt'), ('C:\\x\\a.txt', 'a.txt'), ('..', 'unnamed'),
                ('', 'unnamed'), ('dir/', 'unnamed'), ('a.txt:stream', 'a.txt_stream'), ('CON', '_CON'),
                ('nul.txt', '_nul.txt'), ('com1 .txt', '_com1 .txt'), ('console.txt', 'console.txt'),
                ('a. . ', 'a'), ('\0\n', '__'), ('写真.jpg', '写真.jpg'), ('gpj\u202e.exe', 'gpj_.exe')):
            self.assertEqual(obex.safe_name(given), expected, given)
        long = obex.safe_name('写' * 300 + '.jpg')
        self.assertTrue(long.endswith('.jpg') and len(long.encode()) <= 204)
        self.assertLessEqual(len(obex.safe_name('a.' + 'x' * 500).encode()), 204)


class Control(unittest.TestCase):
    def test_other_addresses_need_a_token(self):
        for host in ('127.0.0.1', '::1', 'localhost'):
            self.assertIsNone(check_listen(host, None))
        for host in ('0.0.0.0', '::', '192.168.1.5', 'some-pc'):
            self.assertIn('token', check_listen(host, None))
            self.assertIsNone(check_listen(host, 'x' * 12))
        self.assertIn('short', check_listen('0.0.0.0', ''))

    def talk(self, token, *lines):
        """What the server answers to these lines before it closes, or to all"""
        async def command(cmd, arguments):
            return {'cmd': cmd, **arguments}

        async def run():
            record = Record()
            server = ControlServer(command, record, token)
            reader, writer = await asyncio.open_connection('127.0.0.1', await server.start('127.0.0.1', 0))
            await asyncio.sleep(0.05)
            record.event('early')       # nothing before the token
            for line in lines:
                writer.write(line.encode() + b'\n')
            writer.write_eof()
            answers = [json.loads(line) for line in (await asyncio.wait_for(reader.read(), 5)).splitlines()]
            writer.close()
            server.close()
            return answers
        return asyncio.run(run())

    def test_token(self):
        token = 'correct horse'
        auth = json.dumps({'id': 0, 'cmd': 'auth', 'token': token})
        self.assertEqual([a['ok'] for a in self.talk(token, auth, '{"id": 1, "cmd": "x", "y": 2}')], [True, True])
        for first in ('{"id": 1, "cmd": "x"}', auth.replace('horse', 'house'), '{"cmd": "auth"}', '[]',
                      '{"cmd": "auth", "token": 5}', '{"cmd": "auth", "token": "\\ud800"}'):
            answers = self.talk(token, first, '{"id": 2, "cmd": "x"}')
            self.assertEqual([a.get('ok') for a in answers], [False], first)

    def test_an_http_request_runs_nothing(self):
        answers = self.talk(None, 'POST / HTTP/1.1', '', '{"id": 1, "cmd": "x"}')
        self.assertEqual([a.get('ok') for a in answers if 'event' not in a], [False])


class Scenario(unittest.TestCase):
    def test_references_and_matches(self):
        saved = {'a': {'n': 5, 'list': [{'x': 'y'}]}}
        self.assertEqual(scenario.fill({'v': '${a.n}', 'w': 'n=${a.n}', 'z': ['${a.list.0.x}']}, saved),
                         {'v': 5, 'w': 'n=5', 'z': ['y']})
        self.assertRaises(scenario.ScenarioError, scenario.fill, '${b}', saved)
        self.assertTrue(matches({'a': [{'x': 1}]}, {'a': [{'x': 1, 'y': 2}], 'b': 3}))
        self.assertFalse(matches({'a': [1]}, {'a': [1, 2]}))

    def test_form(self):
        for steps in ([{}], [{'do': 'x', 'sleep': 1}], [{'wait': 'x', 'mtach': {}}], [{'do': 'x', 'peer': 'b'}], [3]):
            self.assertRaises(scenario.ScenarioError, scenario.check, {'steps': steps})

    def test_the_scenarios_of_the_repository_load(self):
        folder = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'scenarios')
        for name in os.listdir(folder):
            scenario.load(os.path.join(folder, name))


class UsbIpTest(unittest.TestCase):
    def test_packets_are_found_in_the_pieces_of_usb_reads(self):
        from peer.usbip import H4_ACL, H4_EVENT, packet_length
        event = bytes([0x0E, 4, 1, 3, 12, 0])
        self.assertIsNone(packet_length(H4_EVENT, event[:1]))
        self.assertEqual(packet_length(H4_EVENT, event), len(event))
        self.assertIsNone(packet_length(H4_ACL, bytes([1, 0x20, 2])))
        self.assertEqual(packet_length(H4_ACL, bytes([1, 0x20, 0x02, 0x01, 9])), 4 + 0x102)


class BrokerSummaryTest(unittest.TestCase):
    def test_counts(self):
        from peer.central import summary
        event = {'kind': 'event', 'event': '0x0f', 'opcode': '0x0405', 'status': '0x0c'}
        result = summary([
            {'from': 'windows', 'kind': 'command', 'opcode': '0x0405', 'out': [{'to': 'windows', **event}]},
            {'from': 'windows', 'kind': 'command', 'opcode': '0x2017', 'out': [], 'virtual_controller': 'no answer'},
            {'from': 'controller', 'kind': 'event', 'event': '0x04',
             'out': [{'to': 'bluecaster', 'kind': 'event', 'event': '0x04'}]}])
        self.assertEqual(result, {
            'packets': 3, 'ways': {'windows -> windows': 1, 'controller -> bluecaster': 1},
            'events': {'0x04': {'bluecaster': 1, 'windows': 0}}, 'unanswered': {'command 0x2017': 1},
            'unanswered_count': 1,
            'refused': {'0x0405 status 0x0c': 1}})


if __name__ == '__main__':
    unittest.main()
