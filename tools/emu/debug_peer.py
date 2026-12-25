"""Debug peer: the other side of BlueCaster's keyboard, mouse and file sharing,
run by commands and reporting exactly what it sent and received.

    python tools/emu/debug_peer.py                       # virtual link, for --hci-tcp 127.0.0.1:9001
    python tools/emu/debug_peer.py --transport usb:0     # a real adapter
    python tools/emu/peer_scenario.py --connect 127.0.0.1:9021 tools/emu/peer/scenarios/typing.json

Commands are JSON lines over TCP (--control-port). docs/debug-peer.md has the
command reference. Prints "READY" once commands are taken, then one line per
event. Run it with the Python of tools/emu/.venv (setup_env.py).
"""

import argparse
import asyncio
import json
import os
import sys

import bumble.logging

from peer.control import ControlServer, Record, check_listen
from peer.device import PEER_ADDRESS, DebugPeer, open_adapter, open_virtual

HERE = os.path.dirname(os.path.abspath(__file__))
TOKEN_VARIABLE = 'BLUECASTER_PEER_TOKEN'


async def main(args, token):
    if args.transport == 'virtual':
        adapter = await open_virtual(args.port, args.address)
        link = f'127.0.0.1:{args.port}'
    else:
        adapter = await open_adapter(args.transport)
        link = args.transport
    record = Record()
    record.listeners.add(lambda event: print(f'peer: {json.dumps(event)}', flush=True))
    peer = DebugPeer(adapter, record, args.files, args.capture, args.keys, args.broker_trace)
    await peer.start()
    server = ControlServer(peer.run, record, token)
    port = await server.start(args.listen, args.control_port)
    print(f'READY {link} control={args.listen}:{port} address={peer.address}', flush=True)
    try:
        await peer.finished.wait()
    finally:
        server.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--transport', default='virtual', metavar='SPEC',
                        help='"virtual" (default), a Bumble transport for a real adapter, such as usb:0, or '
                             "usbip:127.0.0.1:<port> to stand in for Windows on BlueCaster's virtual controller "
                             '(--shared-radio-emu)')
    parser.add_argument('--port', type=int, default=9001,
                        help='virtual link: TCP port for BlueCaster (--hci-tcp; default %(default)s)')
    parser.add_argument('--address', default=PEER_ADDRESS,
                        help="virtual link: the peer's address (default %(default)s)")
    parser.add_argument('--listen', default='127.0.0.1', metavar='ADDRESS',
                        help='address for commands (default %(default)s); any other than this PC itself needs a token')
    parser.add_argument('--control-port', type=int, default=9021, metavar='PORT',
                        help='TCP port for commands (default %(default)s; 0: a free one)')
    parser.add_argument('--token', help=f'what clients have to know (better: the variable {TOKEN_VARIABLE}, '
                                        'which other programs cannot read off the command line)')
    parser.add_argument('--files', default=os.path.join(HERE, 'out', 'debug-peer'), metavar='DIR',
                        help='the only directory files are received into and sent from (default %(default)s)')
    parser.add_argument('--keys', metavar='FILE', help='keep the pairing keys in this file (default: forget them)')
    parser.add_argument('--capture', metavar='FILE', help="PacketLogger capture of the peer's HCI traffic")
    parser.add_argument('--broker-trace', metavar='FILE',
                        help="BlueCaster's --shared-radio-trace file, for the command broker")
    parser.add_argument('--log-level', default='WARNING')
    parsed = parser.parse_args()
    secret = parsed.token if parsed.token is not None else os.environ.get(TOKEN_VARIABLE)
    problem = check_listen(parsed.listen, secret)
    if problem:
        sys.exit(problem)
    bumble.logging.setup_basic_logging(parsed.log_level)
    try:
        asyncio.run(main(parsed, secret))
    except KeyboardInterrupt:
        pass
