"""Text, key names and mouse actions as input reports of hid_reports.py, and what
BlueCaster makes of such reports (standard library only).

Characters are placed as on a US keyboard. A keyboard sends key positions, so
the layout set in Windows decides which character appears.
"""

from hid_reports import consumer, keyboard, mouse

MODIFIERS = {'ctrl': 0, 'shift': 1, 'alt': 2, 'win': 3, 'rctrl': 4, 'rshift': 5, 'ralt': 6, 'rwin': 7}
MODIFIER_USAGE = 0xE0
KEYS = {
    'enter': 0x28, 'esc': 0x29, 'backspace': 0x2A, 'tab': 0x2B, 'space': 0x2C, 'capslock': 0x39,
    'printscreen': 0x46, 'scrolllock': 0x47, 'pause': 0x48, 'insert': 0x49, 'home': 0x4A, 'pageup': 0x4B,
    'delete': 0x4C, 'end': 0x4D, 'pagedown': 0x4E, 'right': 0x4F, 'left': 0x50, 'down': 0x51, 'up': 0x52,
    'numlock': 0x53, 'menu': 0x65,
    **{f'f{n}': 0x3A + n - 1 for n in range(1, 13)},
}
SHIFT = 1 << MODIFIERS['shift']


def _characters():
    """character -> (modifier bits, usage) on a US keyboard"""
    table = {'\n': (0, 0x28), '\t': (0, 0x2B), ' ': (0, 0x2C)}
    for i, c in enumerate('abcdefghijklmnopqrstuvwxyz'):
        table[c] = (0, 0x04 + i)
        table[c.upper()] = (SHIFT, 0x04 + i)
    rows = (('1234567890', '!@#$%^&*()', 0x1E), ('-=[]\\', '_+{}|', 0x2D), (";'`,./", ':"~<>?', 0x33))
    for plain, shifted, first in rows:
        for i, (p, s) in enumerate(zip(plain, shifted)):
            table[p] = (0, first + i)
            table[s] = (SHIFT, first + i)
    return table


CHARACTERS = _characters()
BUTTONS = {'left': 0, 'right': 1, 'middle': 2, 'back': 3, 'forward': 4}
CONSUMER = {'volume_up': 0, 'volume_down': 1, 'mute': 2, 'play_pause': 3}


def parse_key(key):
    """(modifier bits, usage or 0) of a key: a character, a name of KEYS or
    MODIFIERS, a usage number (4 or "0x04"), or several joined with "+"
    ("ctrl+shift+a")"""
    if isinstance(key, int) and not isinstance(key, bool):
        usage = key
    elif not isinstance(key, str) or not key:
        raise ValueError(f'not a key: {key!r}')
    elif key in CHARACTERS:
        return CHARACTERS[key]
    elif '+' in key[:-1]:
        # The last part may be "+" itself
        head, _, last = key[:-1].rpartition('+')
        bits, usage = parse_key(last + key[-1])
        for name in head.split('+'):
            if name.lower() not in MODIFIERS:
                raise ValueError(f'not a modifier: {name!r}')
            bits |= 1 << MODIFIERS[name.lower()]
        return bits, usage
    elif key.lower() in MODIFIERS:
        return 1 << MODIFIERS[key.lower()], 0
    elif key.lower() in KEYS:
        return 0, KEYS[key.lower()]
    else:
        try:
            usage = int(key, 16) if key.lower().startswith('0x') else -1
        except ValueError:
            usage = -1
    if MODIFIER_USAGE <= usage < MODIFIER_USAGE + 8:
        return 1 << (usage - MODIFIER_USAGE), 0
    if not 4 <= usage < MODIFIER_USAGE:
        raise ValueError(f'not a key: {key!r}')
    return 0, usage


def _pick(table, name, what):
    if name not in table:
        raise ValueError(f'{what} must be one of {", ".join(table)}, not {name!r}')
    return 1 << table[name]


class InputState:
    """What the keyboard and mouse hold down. Each method returns the reports
    of one action, in order."""

    def __init__(self):
        self.clear()

    def clear(self):
        """Nothing held, without reports: the link went down"""
        self.modifiers, self.keys, self.buttons, self.consumer_bits = 0, [], 0, 0

    def held(self):
        return {'modifiers': [n for n, bit in MODIFIERS.items() if self.modifiers >> bit & 1],
                'keys': list(self.keys),
                'buttons': [n for n, bit in BUTTONS.items() if self.buttons >> bit & 1],
                'consumer': [n for n, bit in CONSUMER.items() if self.consumer_bits >> bit & 1]}

    def key_down(self, key):
        bits, usage = parse_key(key)
        keys = self.keys + [usage] if usage and usage not in self.keys else self.keys
        if len(keys) > 6:
            raise ValueError('the keyboard reports six keys at once, and six are held')
        self.modifiers |= bits
        self.keys = keys
        return [keyboard(self.modifiers, *self.keys)]

    def key_up(self, key=None):
        """None: every key and modifier"""
        if key is None:
            self.modifiers, self.keys = 0, []
        else:
            bits, usage = parse_key(key)
            self.modifiers &= ~bits
            self.keys = [k for k in self.keys if k != usage]
        return [keyboard(self.modifiers, *self.keys)]

    def type(self, keys):
        """Each key pressed and released, on top of what is held. `keys`: a
        text, or a list of keys as parse_key takes them"""
        parsed = [parse_key(k) for k in keys]   # all or nothing
        if len(self.keys) > 5 and any(usage for _, usage in parsed):
            raise ValueError('the keyboard reports six keys at once, and six are held')
        reports = []
        for bits, usage in parsed:
            if usage in self.keys:
                raise ValueError(f'the key 0x{usage:02X} is held already')
            reports += [keyboard(self.modifiers | bits, *self.keys, *([usage] if usage else [])),
                        keyboard(self.modifiers, *self.keys)]
        return reports

    def move(self, dx=0, dy=0, steps=1):
        """The pointer moved by (dx, dy) in `steps` reports whose sum is exact"""
        if not 1 <= steps <= 10000:
            raise ValueError('steps must be from 1 to 10000')
        reports, x, y = [], 0, 0
        for i in range(1, steps + 1):
            nx, ny = int(dx * i / steps), int(dy * i / steps)
            if max(abs(nx - x), abs(ny - y)) > 32767:
                raise ValueError('one report moves by 32767 at most: use more steps')
            reports.append(mouse(self.buttons, nx - x, ny - y))
            x, y = nx, ny
        return reports

    def button(self, button='left', action='click'):
        bit = _pick(BUTTONS, button, 'button')
        reports = []
        if action not in ('down', 'up', 'click'):
            raise ValueError(f'action must be down, up or click, not {action!r}')
        if action != 'up':
            self.buttons |= bit
            reports.append(mouse(self.buttons))
        if action != 'down':
            self.buttons &= ~bit
            reports.append(mouse(self.buttons))
        return reports

    def wheel(self, delta):
        """`delta` detents, positive away from the user"""
        if not -127 <= delta <= 127 or not delta:
            raise ValueError('delta must be from -127 to 127 and not 0')
        return [mouse(self.buttons, wheel=delta)]

    def consumer(self, key, action='click'):
        bit = _pick(CONSUMER, key, 'key')
        reports = []
        if action not in ('down', 'up', 'click'):
            raise ValueError(f'action must be down, up or click, not {action!r}')
        if action != 'up':
            self.consumer_bits |= bit
            reports.append(consumer(self.consumer_bits))
        if action != 'down':
            self.consumer_bits &= ~bit
            reports.append(consumer(self.consumer_bits))
        return reports


# PS/2 set 1 scan codes by usage; an extended one (E0 prefix) has 0xE000
_SCAN = {
    **dict(zip(range(0x04, 0x1E), (0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
                                   0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C))),
    **{0x1E + i: 0x02 + i for i in range(10)},
    **dict(zip(range(0x28, 0x3A), (0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28,
                                   0x29, 0x33, 0x34, 0x35, 0x3A))),
    **{0x3A + i: 0x3B + i for i in range(10)}, 0x44: 0x57, 0x45: 0x58,
    0x46: 0xE037, 0x47: 0x46,
    **dict(zip(range(0x49, 0x54), (0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, 0xE04D, 0xE04B, 0xE050,
                                   0xE048, 0xE045))),
    0x65: 0xE05D,
    0xE0: 0x1D, 0xE1: 0x2A, 0xE2: 0x38, 0xE3: 0xE05B, 0xE4: 0xE01D, 0xE5: 0x36, 0xE6: 0xE038, 0xE7: 0xE05C,
}
_VIRTUAL_KEY = {0x48: 0x13}                     # Pause has no scan code to inject
_CONSUMER_VK = (0xAF, 0xAE, 0xAD, 0xB3)         # by bit of report 3
_BUTTON_NAME = ('Left', 'Right', 'Middle', 'X1', 'X2')


def _key_line(usage, down):
    direction = 'down' if down else 'up'
    if usage in _VIRTUAL_KEY:
        return f'vk 0x{_VIRTUAL_KEY[usage]:02x} {direction}'
    scan = _SCAN[usage]
    return f'key 0x{scan & 0xFF:02x}{" ext" if scan >> 8 else ""} {direction}'


def expected_record(reports):
    """The lines BlueCaster's recording input helper (--hid-helper-record)
    writes for these input reports, given as bytes or hex. Written from the
    report layout and the scan code tables, not from BlueCaster's decoder."""
    lines, last = [], {}
    for r in reports:
        r = bytes.fromhex(r) if isinstance(r, str) else r
        if r[0] == 1:
            now = {MODIFIER_USAGE + i for i in range(8) if r[1] >> i & 1} | {k for k in r[3:9] if k}
            old, last[1] = last.get(1, set()), now
            # Keys go up before modifiers and down after them
            lines += [_key_line(u, False) for u in sorted(old - now)]
            downs = now - old
            lines += [_key_line(u, True) for u in sorted(downs, key=lambda u: (u < MODIFIER_USAGE, u))]
        else:
            width, name = (5, lambda i: f'button {_BUTTON_NAME[i]}') if r[0] == 2 else \
                          (4, lambda i: f'vk 0x{_CONSUMER_VK[i]:02x}')
            old, now = last.get(r[0], 0), r[1]
            last[r[0]] = now
            lines += [f'{name(i)} up' for i in range(width) if (old & ~now) >> i & 1]
            lines += [f'{name(i)} down' for i in range(width) if (now & ~old) >> i & 1]
            if r[0] == 2:
                dx, dy, wheel = (int.from_bytes(b, 'little', signed=True) for b in (r[2:4], r[4:6], r[6:7]))
                if dx or dy:
                    lines.append(f'move {dx} {dy}')
                if wheel:
                    lines.append(f'wheel {wheel * 120}')
    return lines


def merge_moves(lines):
    """`lines` with moves that follow each other added up, wheel turns too:
    BlueCaster may join them while its input helper is busy"""
    merged = []
    for line in lines:
        kind, *values = line.split()
        if kind in ('move', 'wheel') and merged and merged[-1].split()[0] == kind:
            before = merged.pop().split()[1:]
            line = ' '.join([kind] + [str(int(a) + int(b)) for a, b in zip(before, values)])
        merged.append(line)
    return merged
