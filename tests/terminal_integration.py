#!/usr/bin/env python3
"""Linux end-to-end tests using the real manager, CLI, outer PTY and Bash.
Run after: cargo build -p shelf-session -p shelf-cli
Set SHELF_TEST_BINARY to a built shelf executable to test a single-file installation.
No third-party Python dependencies. All discovery and process state is isolated.
"""
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]


def send(sock, message):
    data = json.dumps(message).encode()
    sock.sendall(struct.pack('!I', len(data)) + data)


def exact(sock, count):
    data = b''
    while len(data) < count:
        chunk = sock.recv(count - len(data))
        assert chunk, 'manager disconnected unexpectedly'
        data += chunk
    return data


def receive(sock):
    return json.loads(exact(sock, struct.unpack('!I', exact(sock, 4))[0]))


class Harness:
    def __init__(self, directory):
        self.directory = Path(directory)
        binary = os.environ.get('SHELF_TEST_BINARY')
        if binary:
            install = self.directory / 'Shelf installation'
            install.mkdir()
            shelf = shutil.copy2(binary, install / 'shelf')
            self.manager_command = [shelf, 'session']
            self.cli_command = [shelf, 'terminal']
        else:
            self.manager_command = [ROOT / 'target/debug/shelf-session']
            self.cli_command = [ROOT / 'target/debug/shelf-cli']
        self.env = dict(os.environ, SHELF_RUNTIME_DIR=str(self.directory / 'runtime'), TERM='xterm-256color', LC_ALL='C')
        self.log = open(self.directory / 'manager.log', 'wb')
        self.manager = subprocess.Popen(self.manager_command + (['--parent-pipe'] if binary else []),
                                        stdin=subprocess.PIPE if binary else None,
                                        env=self.env, stdout=self.log, stderr=self.log)
        self.cli = None
        self.gui = None
        self.master = self.slave = None
        self.output = b''
        deadline = time.monotonic() + 5
        while not (self.directory / 'runtime/endpoint.json').exists():
            assert self.manager.poll() is None, 'manager startup failed'
            assert time.monotonic() < deadline, 'discovery timeout'
            time.sleep(.02)
        self.endpoint = json.loads((self.directory / 'runtime/endpoint.json').read_text())

    def connect(self):
        host, port = self.endpoint['address'].split(':')
        sock = socket.create_connection((host, int(port)), timeout=5)
        send(sock, {'type': 'Hello', 'token': self.endpoint['token'], 'role': {'kind': 'Gui'}})
        assert receive(sock)['type'] == 'Welcome'
        return sock

    def launch_cli(self, parent_shell=False):
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
        self.original = termios.tcgetattr(self.slave)
        command = [*self.cli_command, '--name', 'Development']
        if parent_shell:
            command = ['bash', '--noprofile', '--norc', '-c',
                       '"$@"; status=$?; printf "PARENT_SHELL_RESUMED\\n"; exit "$status"',
                       'shelf-test', *command]
        self.cli = subprocess.Popen(command,
                                    cwd=ROOT, env=self.env, stdin=self.slave, stdout=self.slave,
                                    stderr=self.slave, start_new_session=True)
        self.until(b'[Development] $ ')
        self.gui = self.connect()
        terminals = [t for t in receive(self.gui)['terminals'] if t['connected']]
        assert len(terminals) == 1 and terminals[0]['name'] == 'Development'
        self.id = terminals[0]['id']

    def drain(self, timeout=.05):
        if select.select([self.master], [], [], timeout)[0]:
            try:
                chunk = os.read(self.master, 65536)
            except OSError as error:
                if error.errno == errno.EIO:
                    return
                raise
            self.output += chunk

    def until(self, marker, timeout=5):
        deadline = time.monotonic() + timeout
        while marker not in self.output:
            self.drain()
            assert time.monotonic() < deadline, f'terminal timeout: {marker!r}; output={self.output[-2000:]!r}'
        return self.output

    def state(self, expected):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            event = receive(self.gui)
            if event['type'] == 'Snapshot':
                for terminal in event['terminals']:
                    if terminal['id'] == self.id and terminal['state'] == expected:
                        return terminal
        raise AssertionError(f'missing {expected}')

    def removed(self):
        while True:
            event = receive(self.gui)
            if event['type'] == 'Snapshot':
                assert all(t['connected'] for t in event['terminals'])
                assert not any(t['id'] == self.id for t in event['terminals']), 'disconnect must remove the session, not complete it'
                return

    def run(self, command):
        self.output = b''
        send(self.gui, {'type': 'Execute', 'terminal_id': self.id, 'command': command})
        self.state('Starting')
        return self.state('Running')['execution_id']

    def finished(self, code=0):
        result = self.state('Idle')['last_result']
        if code is not None:
            assert result['exit_code'] == code, result
        self.until(b'[Development] $ ')
        return result

    def close(self):
        if self.gui:
            self.gui.close()
        for process in [self.cli, self.manager]:
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        for fd in [self.master, self.slave]:
            if fd is not None:
                os.close(fd)
        self.log.close()


def main():
    with tempfile.TemporaryDirectory(prefix='shelf-test-') as directory:
        h = Harness(directory)
        try:
            runtime = h.directory / 'runtime'
            assert runtime.stat().st_mode & 0o777 == 0o700
            assert (runtime / 'endpoint.json').stat().st_mode & 0o777 == 0o600
            duplicate = subprocess.run(h.manager_command, env=h.env, capture_output=True, timeout=5)
            assert duplicate.returncode != 0 and b'already running' in duplicate.stderr
            assert json.loads((runtime / 'endpoint.json').read_text()) == h.endpoint
            print('PASS private discovery and single-manager lock', flush=True)
            h.launch_cli()
            print('PASS real CLI registration and GUI-protocol discovery', flush=True)
            h.output = b''
            os.write(h.master, b'  clear  \r')
            h.until(b'\x1b[2J\x1b[3J\x1b[H')
            h.until(b'[Development] $ ')
            send(h.gui, {'type': 'List'})
            event = receive(h.gui)
            assert event['type'] == 'Snapshot'
            terminal, = event['terminals']
            assert terminal['id'] == h.id and terminal['state'] == 'Idle'
            assert terminal['last_result'] is None
            print('PASS local clear erases screen and scrollback and redraws the idle prompt', flush=True)
            h.run('cargo --version')
            h.finished()
            assert b'cargo 1.' in h.output
            header = h.output.replace(b'\x1b[?2004l', b'')
            assert header.startswith(b'\r\n\x1b[36m[Shelf]\x1b[39m cargo --version')
            assert b'\x1b[32m[exit: 0]\x1b[39m' in h.output
            assert b'[Development] $ \x1b[39m' in h.output
            print('PASS remote cargo execution and idle completion', flush=True)
            h.run("printf 'out-%04d\\n' {1..1600}; printf 'err-%s' final >&2")
            output = h.until(b'[Development] $ ')
            h.finished()
            expected = b''.join(f'out-{i:04}\r\n'.encode() for i in range(1, 1601)) + b'err-final'
            assert expected in output
            footer = output.split(expected, 1)[1]
            assert b'\x1b[?1049l' not in footer, 'plain output must not restore an old cursor'
            assert footer.index(b'[exit: 0]') < footer.index(b'[Development] $ ')
            print('PASS multiline stdout and final stderr precede the next prompt', flush=True)
            started = time.monotonic()
            h.run('for i in 1 2 3; do echo "$i"; sleep 1; done')
            h.until(b'\r\n1\r\n')
            first = time.monotonic() - started
            assert first < 1.5, first
            h.until(b'\r\n2\r\n')
            second = time.monotonic() - started
            assert .8 < second < 2.5, second
            h.finished()
            assert time.monotonic() - started >= 2.8
            print('PASS live output before command completion', flush=True)
            h.run("printf '\\033[32mGreen text\\033[0m\\n'")
            h.finished()
            assert b'\x1b[32mGreen text\x1b[0m\r\n' in h.output
            print('PASS ANSI sequences preserved', flush=True)
            execution = h.run("printf '\\033[?1049h'; sleep 30")
            h.until(b'\x1b[?1049h')
            send(h.gui, {'type': 'Execute', 'terminal_id': h.id, 'command': 'echo MUST_NOT_RUN'})
            event = receive(h.gui)
            assert event['type'] == 'Error' and 'busy' in event['message'], event
            send(h.gui, {'type': 'Stop', 'terminal_id': h.id, 'execution_id': execution})
            h.state('Stopping')
            result = h.finished(code=None)
            assert result['exit_code'] != 0
            assert f"\x1b[31m[exit: {result['exit_code']}]\x1b[39m".encode() in h.output
            assert h.output.count(b'\x1b[?1049l') == 1
            assert h.output.index(b'\x1b[?1049l') < h.output.index(b'[exit: ')
            assert b'MUST_NOT_RUN' not in h.output
            print('PASS busy rejection, Stop and slot release', flush=True)
            h.output = b''
            os.write(h.master, b'printf "DIRECT_OK\\n"\r')
            h.state('Starting')
            h.state('Running')
            h.finished()
            assert b'\r\nDIRECT_OK\r\n' in h.output
            header = h.output.replace(b'\x1b[?2004l', b'')
            assert b'printf "DIRECT_OK\\n"\r\n\x1b[36m[Shelf]' in header
            print('PASS direct keyboard command uses manager lifecycle', flush=True)
            h.output = b''
            os.write(h.master, b'echo FIRST\necho SECOND\necho PAR')
            h.finished()
            h.finished()
            h.until(b'[Development] $ \x1b[39mecho PAR')
            os.write(h.master, b'TIAL\r')
            h.finished()
            markers = [b'\r\nFIRST\r\n', b'\r\nSECOND\r\n', b'\r\nPARTIAL\r\n']
            h.until(markers[-1])
            assert all(h.output.count(marker) == 1 for marker in markers)
            assert h.output.index(markers[0]) < h.output.index(markers[1]) < h.output.index(markers[2])
            print('PASS unmarked multiline input preserves order and an editable trailing line', flush=True)

            h.output = b''
            os.write(h.master, b'\x1b[20')
            time.sleep(.05)
            os.write(h.master, b'0~echo READY; read -r answer; echo "ANSWER=$answer"\r')
            time.sleep(.05)
            os.write(h.master, b'\necho AFTER_READ\n\x1b[20')
            h.drain(.1)
            assert b'[Shelf]' not in h.output
            os.write(h.master, b'1~')
            h.until(b'\r\nREADY\r\n')
            os.write(h.master, b'keyboard\r')
            h.finished()
            h.finished()
            h.until(b'\r\nAFTER_READ\r\n')
            assert h.output.count(b'\r\nANSWER=keyboard\r\n') == 1
            assert h.output.count(b'\r\nAFTER_READ\r\n') == 1
            before, _, h.output = h.output.partition(b'\r\nAFTER_READ\r\n')
            assert before.count(b'[Development] $ ') == 1
            h.until(b'[Development] $ ')
            print('PASS split paste markers and CRLF keep queued commands separate from child stdin', flush=True)
            h.run('test -t 0 && test -t 1 && printf "TTY_READY\\n"; read -r answer; printf "ANSWER=%s\\n" "$answer"; stty size')
            h.until(b'\r\nTTY_READY\r\n')
            fcntl.ioctl(h.slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
            time.sleep(.1)
            os.write(h.master, b'hello from keyboard\r')
            h.finished()
            assert b'ANSWER=hello from keyboard\r\n40 100\r\n' in h.output, h.output
            print('PASS interactive input, real TTY descriptors and resize', flush=True)
            nano_file = h.directory / 'nano.txt'
            h.run('nano --ignorercfiles ' + shlex.quote(str(nano_file)))
            h.until(b'GNU nano')
            os.write(h.master, b'SHELF_NANO_OK')
            os.write(h.master, b'\x0f')
            h.until(b'File Name to Write:')
            os.write(h.master, b'\r')
            h.until(b'Wrote 1 line')
            os.write(h.master, b'\x18')
            h.finished()
            assert nano_file.read_text() == 'SHELF_NANO_OK\n'
            print('PASS nano full-screen editing, save and exit', flush=True)
            assert h.output.count(b'\x1b[?1049l') == h.output.count(b'\x1b[?1049h')
            h.run('sleep 30')
            os.write(h.master, b'\x03')
            assert h.finished(code=None)['exit_code'] != 0
            print('PASS Ctrl-C forwarded to foreground PTY process', flush=True)
            h.run('pwd; cd /tmp; export SHELF_TEST_VAR=changed')
            h.finished()
            assert str(ROOT).encode() in h.output
            h.run('pwd; printf "VAR=%s\\n" "${SHELF_TEST_VAR-unset}"')
            h.finished()
            assert str(ROOT).encode() in h.output and b'VAR=unset\r\n' in h.output
            print('PASS launch directory retained and independent shell executions', flush=True)
            h.run('sleep 30')
            h.cli.terminate()
            h.cli.wait(timeout=5)
            h.removed()
            assert termios.tcgetattr(h.slave) == h.original
            print('PASS active disconnect and terminal-mode restoration on SIGTERM', flush=True)
            h.gui.close()
            os.close(h.master)
            os.close(h.slave)
            h.output = b''
            h.launch_cli(parent_shell=True)
            h.run('exit')
            h.finished()
            assert h.cli.poll() is None, 'remote exit must only exit its command shell'
            h.output = b''
            os.write(h.master, b'  exit  \r')
            h.until(b'PARENT_SHELL_RESUMED\r\n')
            h.cli.wait(timeout=5)
            assert h.cli.returncode == 0
            h.removed()  # No intermediate execution snapshot: exit is local.
            assert termios.tcgetattr(h.slave) == h.original
            print('PASS local exit returns to parent shell and restores terminal; remote exit stays a command', flush=True)
            h.gui.close()
            os.close(h.master)
            os.close(h.slave)
            h.output = b''
            h.launch_cli()
            h.run('sleep 30')
            if h.manager.stdin:
                h.manager.stdin.close()
            else:
                h.manager.terminate()
            h.manager.wait(timeout=5)
            h.cli.wait(timeout=5)
            assert h.cli.returncode != 0
            assert termios.tcgetattr(h.slave) == h.original
            print('PASS manager disconnect kills active command and restores terminal', flush=True)
            assert not (runtime / 'endpoint.json').exists()
            print('PASS discovery cleanup', flush=True)
        finally:
            h.close()


if __name__ == '__main__':
    main()
