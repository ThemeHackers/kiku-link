"""What differs between Windows and POSIX (Linux, macOS) for the scripts of
tools/emu (standard library only)."""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
WINDOWS = os.name == 'nt'

# bluecaster-core options whose cases run on Windows only so far -> why. Cases that
# use one are skipped elsewhere.
WINDOWS_ONLY_OPTIONS = {
    '--session-agent': 'the session agent talks to the core over a named pipe',
    '--capture-agent': 'the session agent talks to the core over a named pipe',
    '--hid-helper-record': 'the input helper is a Windows process with a named pipe',
}


def venv_dir():
    """The virtual environment: BLUECASTER_EMU_VENV, or tools/emu/.venv"""
    return os.path.abspath(os.environ.get('BLUECASTER_EMU_VENV') or os.path.join(HERE, '.venv'))


def venv_python():
    return os.path.join(venv_dir(), *(('Scripts', 'python.exe') if WINDOWS else ('bin', 'python')))


def exe(name):
    """The file name of a program"""
    return name + '.exe' if WINDOWS else name


def decoder_path(build_dir, config):
    """Where CMake puts bluecaster_decode: Visual Studio builds have a folder
    per configuration, Makefile and Ninja builds do not"""
    folder = os.path.join(build_dir, 'a2dp_decode')
    return os.path.join(folder, config, exe('bluecaster_decode')) if WINDOWS else os.path.join(folder, 'bluecaster_decode')


def socket_path(config_dir, instance):
    """Where the core of a test instance listens on Linux and macOS
    (crates/platform/ipc/src/socket.rs)"""
    runtime = '' if sys.platform == 'darwin' else os.environ.get('XDG_RUNTIME_DIR', '')
    folder = os.path.join(runtime, 'bluecaster') if os.path.isabs(runtime) else os.path.join(config_dir, 'run')
    return os.path.join(folder, f'core-{instance}.sock')


# The longest path of a Unix domain socket: macOS' limit, below Linux' 107
MAX_SOCKET_PATH = 103


def ipc_config_dir(out, instance):
    """The configuration folder of a case whose core serves the IPC:
    <out>/config. Where that makes the socket's path too long, a link in /tmp
    that points there (remove_config_link)."""
    config = os.path.join(out, 'config')
    if WINDOWS or len(os.fsencode(socket_path(config, instance))) <= MAX_SOCKET_PATH:
        return config
    os.makedirs(config, exist_ok=True)
    link = f'/tmp/bc-{instance}'
    if os.path.realpath(link) != os.path.realpath(config):
        remove_config_link(link)
        os.symlink(os.path.abspath(config), link)
    return link


def remove_config_link(config):
    """Removes what ipc_config_dir made, if it is a link"""
    if os.path.islink(config):
        os.remove(config)


def needs_windows(bluecaster_args):
    """Why a case with these bluecaster-core arguments cannot run on this
    system, or None"""
    if WINDOWS:
        return None
    return next((f'needs Windows: {why}' for option, why in WINDOWS_ONLY_OPTIONS.items() if option in bluecaster_args),
                None)
