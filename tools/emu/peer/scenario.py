"""Replays a scenario: a JSON file with steps for one or more debug peers
(docs/debug-peer.md; standard library only).

A step is one of
    {"do": "<command>", ...arguments, "expect": {...}, "expect_error": "...", "save": "<name>", "timeout": s}
    {"wait": "<event>", "match": {...}, "save": "<name>", "timeout": s}
    {"sleep": s}
and may name the peer it is for ("peer": "b"; default: the first one).
"${name.field}" in a value stands for a field of a result saved before.
"""

import json
import re
import time

from .client import PeerError, matches

STEP_KEYS = {
    'do': {'do', 'peer', 'expect', 'expect_error', 'save', 'timeout'},   # and the command's arguments
    'wait': {'wait', 'peer', 'match', 'save', 'timeout'},
    'sleep': {'sleep'},
}
REFERENCE = re.compile(r'\$\{([^}]+)\}')


class ScenarioError(Exception):
    pass


def load(path):
    with open(path, encoding='utf-8') as f:
        return check(json.load(f))


def check(scenario):
    """The scenario, once its form is right"""
    if not isinstance(scenario, dict) or not isinstance(scenario.get('steps'), list):
        raise ScenarioError('a scenario is an object with a list of "steps"')
    peers = scenario.setdefault('peers', ['peer'])
    for number, step in enumerate(scenario['steps'], 1):
        kinds = [k for k in STEP_KEYS if isinstance(step, dict) and k in step]
        if len(kinds) != 1:
            raise ScenarioError(f'step {number}: needs exactly one of do, wait and sleep')
        extra = set(step) - STEP_KEYS[kinds[0]] - {'comment'}
        if extra and kinds[0] != 'do':
            raise ScenarioError(f'step {number}: unknown {", ".join(sorted(extra))}')
        if step.get('peer', peers[0]) not in peers:
            raise ScenarioError(f'step {number}: no peer {step["peer"]!r} in "peers"')
    return scenario


def fill(value, saved):
    """`value` with its ${...} references replaced; a value that is only one
    reference keeps the type of what it stands for"""
    def look_up(path):
        found = saved
        for part in path.split('.'):
            try:
                found = found[int(part)] if isinstance(found, list) else found[part]
            except (KeyError, IndexError, ValueError, TypeError):
                raise ScenarioError(f'nothing saved as ${{{path}}}') from None
        return found
    if isinstance(value, dict):
        return {k: fill(v, saved) for k, v in value.items()}
    if isinstance(value, list):
        return [fill(v, saved) for v in value]
    if not isinstance(value, str):
        return value
    whole = REFERENCE.fullmatch(value)
    return look_up(whole.group(1)) if whole else REFERENCE.sub(lambda m: str(look_up(m.group(1))), value)


def run(scenario, clients, say=lambda line: None):
    """Runs the steps with `clients` (peer name -> PeerClient) and returns
    what was saved. The first step that fails raises ScenarioError."""
    saved = {}
    for number, step in enumerate(scenario['steps'], 1):
        client = clients[step.get('peer', scenario['peers'][0])]
        what = f'step {number} ({step.get("do") or step.get("wait") or "sleep"})'
        step = fill(step, saved)
        if 'sleep' in step:
            time.sleep(step['sleep'])
            continue
        try:
            if 'wait' in step:
                result = client.wait(step['wait'], step.get('timeout', 10), **step.get('match', {}))
            else:
                arguments = {k: v for k, v in step.items() if k not in STEP_KEYS['do'] | {'comment'}}
                result = client.do(step['do'], step.get('timeout', 60), **arguments)
                if 'expect_error' in step:
                    raise ScenarioError(f'{what}: worked, expected an error')
        except PeerError as e:
            if 'expect_error' in step and step['expect_error'] in str(e):
                say(f'{what}: failed as expected')
                continue
            raise ScenarioError(f'{what}: {e}') from None
        if 'expect' in step and not matches(step['expect'], result):
            raise ScenarioError(f'{what}: got {json.dumps(result)}, expected {json.dumps(step["expect"])}')
        if 'save' in step:
            saved[step['save']] = result
        say(f'{what}: {json.dumps(result)}')
    return saved
