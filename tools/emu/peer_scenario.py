"""Replays a scenario against running debug peers, or sends one command
(docs/debug-peer.md; standard library only).

    python tools/emu/peer_scenario.py --connect 127.0.0.1:9021 tools/emu/peer/scenarios/typing.json
    python tools/emu/peer_scenario.py --connect a=127.0.0.1:9021 --connect b=127.0.0.1:9022 push.json
    python tools/emu/peer_scenario.py --command '{"cmd": "type", "text": "hello"}'

Exit code 0 when every step passed.
"""

import argparse
import json
import os
import sys

from peer import scenario
from peer.client import PeerClient, PeerError


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('scenario', nargs='?', help='the scenario file (JSON)')
    parser.add_argument('--connect', action='append', metavar='[NAME=]HOST:PORT',
                        help='a debug peer; repeat for a scenario with several (default: 127.0.0.1:9021)')
    parser.add_argument('--command', metavar='JSON', help='send this one command instead and print its result')
    parser.add_argument('--token', default=os.environ.get('BLUECASTER_PEER_TOKEN'),
                        help='the token of the peers (default: the variable BLUECASTER_PEER_TOKEN)')
    args = parser.parse_args()
    if (args.scenario is None) == (args.command is None):
        parser.error('give a scenario file or --command')
    clients = {}
    try:
        steps = scenario.load(args.scenario) if args.scenario else {'peers': ['peer']}
        targets = args.connect or ['127.0.0.1:9021']
        if len(targets) != len(steps['peers']):
            parser.error(f'the scenario needs {len(steps["peers"])} --connect: {", ".join(steps["peers"])}')
        for name, target in zip(steps['peers'], targets):
            given, _, address = target.rpartition('=')
            host, _, port = address.rpartition(':')
            clients[given or name] = PeerClient(host.strip('[]'), int(port), args.token)
        if set(clients) != set(steps['peers']):
            parser.error(f'the scenario names its peers {", ".join(steps["peers"])}')
        if args.command:
            command = json.loads(args.command)
            print(json.dumps(clients['peer'].do(command.pop('cmd'), **command), indent=2))
            return 0
        scenario.run(steps, clients, lambda line: print(line, flush=True))
        print('PASS')
        return 0
    except (scenario.ScenarioError, PeerError, OSError, ValueError, KeyError) as e:
        print(f'FAIL {e}')
        return 1
    finally:
        for client in clients.values():
            client.close()


if __name__ == '__main__':
    sys.exit(main())
