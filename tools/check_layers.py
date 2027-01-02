#!/usr/bin/env python3
"""Checks the layers of the workspace (docs/architecture.md, Crate Structure).

A crate's layer is its folder: crates/<layer>/<crate>, or app/src/<program>
for the programs. Three rules hold for every crate's own dependencies
([dependencies], with those for one target only; not dev- or
build-dependencies):

1. A crate depends on crates of its own layer and of the layers ALLOWED lists.
2. Only the crates that own a part of the operating system (OS_LAYERS,
   OS_CRATES) depend on win-sys, mac-sys, linux-sys, windows or wasapi. Any other
   crate takes what it needs through a hook or a trait that such a crate fills in.
3. No crate of the OS_FREE_LAYERS reaches one of those crates, also not
   through others. There are no exceptions to this rule.

A dependency that breaks a rule fails the check, unless EXCEPTIONS lists it
with its reason. An exception that nothing uses any more fails too, so the
list only holds what is there.

Reads the manifests only (cargo metadata --no-deps): no build, no network, no
submodules. Usage: python tools/check_layers.py
Exit status is 1 if a rule is broken.
"""
# SPDX-License-Identifier: Apache-2.0 OR MIT

import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Audio passes through the layers in this order: audio, codecs, processing,
# profiles, stack, transport. A layer may use the ones before it. The stack
# drives the transports, so there the later layer is the one used.
ALLOWED = {
    "audio": set(),
    "codecs": {"audio"},
    "processing": {"audio", "codecs"},
    "profiles": {"audio", "codecs", "processing"},
    # Not the codecs: the stack knows none
    "stack": {"audio", "processing", "profiles", "transport"},
    "transport": set(),
    # Runs the audio devices in the user's session (session-host)
    "platform": {"audio"},
    "app": {"audio", "codecs", "processing", "profiles", "stack", "transport", "platform"},
    # Developer tools (tools/<name>)
    "tools": {"app"},
}

# The crates and programs of the operating system's Rust APIs
OS_APIS = {"win-sys", "mac-sys", "windows", "windows-core", "windows-sys", "wasapi", "oo7", "zbus", "ashpd",
           "hci-socket-sys", "linux-sys", "pipewire"}
# Who may use them: the platform layer, and of the other layers the crates
# whose subject is a piece of the operating system: a device, memory shared
# with another process, or a program and its own process. A crate that also
# does something else hands that part of it over and stays off this list.
OS_LAYERS = {"platform"}
OS_CRATES = {
    # Audio devices, and the shared memory that carries audio between the
    # core and its session agent
    "audio-capture",
    "audio-devices",
    "audio-render",
    "pcm-link",
    # The adapter
    "hci-transport",
    # Keyboard and mouse input passed to Windows, from the core's process or
    # from the helper's own
    "input-helper",
    # The helper that opens a controller of the system's driver (Linux)
    "bluecaster-hci-open",
    # The emulated devices' Bluetooth host: it can take an adapter from Linux
    "bluecaster-emu-host",
    # The programs; ui-host is the window's process without its window
    "bluecaster-core-exe",
    "bluecaster-driver",
    "bluecaster-ui",
    "ui-host",
}

# Their crates get the adapter, input and audio handed over as traits, by the
# program that starts them
OS_FREE_LAYERS = {"stack"}

# (crate, dependency): why it is allowed
EXCEPTIONS = {
    # --- Against the order of the layers
    ("auracast", "bt-api"): "reaches the stack only through its neutral API",
    # --- The emulator is independent of what it tests
    ("bluecaster-emu", "bt-hci"): "writes its captures in the core's format, with the same code",
    ("bluecaster-emu-test", "ipc"): "asks where a core has its socket; it writes the messages itself",
    ("bluecaster-emu-usb", "bt-chips"): "loads a real adapter's firmware before the emulated device starts",
    ("bluecaster-lea-probe", "lc3-sys"): "plays what it receives; it does not check BlueCaster's sound",
    # --- The platform layer uses plain data of other layers
    ("win-sys", "driver-info"): "fills in what is known of a USB device and its driver",
    ("os-api", "driver-info"): "its USB devices and their drivers are that data",
    ("os-host", "driver-info"): "implements os-api, whose USB devices are that data",
    ("win-sys", "hid-types"): "the inputs it injects",
    ("session-host", "le-audio"): "the media control model it fills in from Windows' players",
}


def layer(package, root):
    """The layer of a workspace package, from its folder"""
    parts = os.path.relpath(package["manifest_path"], root).replace("\\", "/").split("/")
    return parts[1] if parts[0] == "crates" else parts[0]


def os_path(name, dependencies):
    """The way from a crate to an operating system API through workspace
    crates, None without one"""
    paths, seen = [[name]], {name}
    for path in paths:
        for dependency in sorted(dependencies.get(path[-1], ())):
            if dependency in OS_APIS:
                return path + [dependency]
            if dependency not in seen:
                seen.add(dependency)
                paths.append(path + [dependency])
    return None


def main():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE,
    ).stdout
    meta = json.loads(out)
    layers = {p["name"]: layer(p, meta["workspace_root"]) for p in meta["packages"]}
    dependencies = {
        p["name"]: {d["name"] for d in p["dependencies"] if d["kind"] is None} for p in meta["packages"]
    }
    errors = []
    used = set()
    checked = 0
    for name in sorted(n for n, l in layers.items() if l not in ALLOWED):
        errors.append(f"{name}: its folder is of no known layer ({layers[name]})")
    for package in meta["packages"]:
        name, own = package["name"], layers[package["name"]]
        if own not in ALLOWED:
            continue
        path = os_path(name, dependencies) if own in OS_FREE_LAYERS else None
        if path and len(path) > 2:
            errors.append(f"{' -> '.join(path)}: the {own} layer may not reach the operating system")
        for dependency in sorted(dependencies[name]):
            checked += 1
            broken = None
            if dependency in OS_APIS:
                if own not in OS_LAYERS and name not in OS_CRATES:
                    broken = "only the crates that own a part of the operating system may use it"
            elif dependency in layers:
                to = layers[dependency]
                if to != own and to not in ALLOWED[own]:
                    broken = f"the {own} layer may not use the {to} layer"
            if broken is None:
                continue
            if (name, dependency) in EXCEPTIONS:
                used.add((name, dependency))
            else:
                errors.append(f"{name} -> {dependency}: {broken}")
    for name, dependency in sorted(set(EXCEPTIONS) - used):
        errors.append(f"{name} -> {dependency}: listed as an exception, but not needed")
    if errors:
        print("The layers are broken (docs/architecture.md, Crate Structure):")
        for e in errors:
            print(f"  {e}")
        print("Take what the crate needs through a hook or a trait, or move the code to the layer")
        print("that owns it. A new exception goes into EXCEPTIONS in tools/check_layers.py.")
        return 1
    print(f"layers OK: {len(layers)} crates, {checked} dependencies, {len(EXCEPTIONS)} exceptions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
