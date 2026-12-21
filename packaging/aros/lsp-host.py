#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (c) 2026 John Knipper
"""Run language servers for an AROS machine: the host side of lsp-relay.

lsp-host.py CONFIG

CONFIG is JSON:

    {"listen": "192.168.110.72:7878",
     "servers": {"rust-analyzer": ["/Users/me/.cargo/bin/rust-analyzer"]},
     "paths": [["DATA:demo/hello", "/Users/me/demo/hello"]]}

lsp-relay, installed on the AROS machine under a server's name, connects and
sends one JSON line: the server, its arguments and the AROS current directory.
With arguments (`--help`, `--version`) the server runs once and its output
goes back. Without, it runs as a language server: each LSP message is decoded
and every path or file URI under a mapped AROS directory is rewritten to the
host directory, and back in the server's messages. "trace": true logs one
line per message (direction, method or result, id). The project must exist on
both sides (same files); open buffers travel in the messages as usual.

AROS file URIs are the ones Zed's url crate writes for DOS paths: every name
percent-encoded, the colon included (DATA:demo/a b.rs is
file:///DATA%3Ademo/a%20b.rs).
"""
import json
import os
import socket
import subprocess
import sys
import threading
import urllib.parse

UNRESERVED = frozenset(b'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~')


def log(*parts):
    print('[lsp-host]', *parts, file=sys.stderr, flush=True)


def aros_uri(path):
    """The URI Zed's url crate gives an AROS path."""
    names = path.encode('utf-8').split(b'/')
    quoted = ['' .join(chr(b) if b in UNRESERVED else '%%%02X' % b for b in name) for name in names]
    return 'file:///' + '/'.join(quoted)


def host_uri(path):
    return 'file://' + urllib.parse.quote(path, safe='/')


def uri_path(uri):
    """The decoded path of a file URI without its host part, or None."""
    if not uri[:7].lower() == 'file://':
        return None
    rest = uri[7:]
    if rest.startswith('/'):
        rest = rest[1:]
    return urllib.parse.unquote(rest)


class Paths:
    def __init__(self, pairs):
        # AROS names compare without case; host paths with it.
        self.pairs = [(a.rstrip('/'), h.rstrip('/')) for a, h in pairs]

    @staticmethod
    def under(path, root, fold):
        p, r = (path.lower(), root.lower()) if fold else (path, root)
        return p == r or p.startswith(r + '/') or (r.endswith(':') and p.startswith(r))

    def to_host(self, text):
        path = uri_path(text)
        for aros, host in self.pairs:
            if path is not None and self.under(path, aros, True):
                return host_uri(host + path[len(aros):])
            if path is None and self.under(text, aros, True):
                return host + text[len(aros):]
        if path is not None and ':' in path.split('/')[0]:
            log('unmapped AROS file URI', text)
        return text

    def to_aros(self, text):
        path = uri_path(text)
        for aros, host in self.pairs:
            if path is not None and self.under('/' + path, host, False):
                return aros_uri(aros + ('/' + path)[len(host):])
            if path is None and self.under(text, host, False):
                return aros + text[len(host):]
        return text

    def walk(self, value, convert):
        if isinstance(value, str):
            return convert(value)
        if isinstance(value, list):
            return [self.walk(item, convert) for item in value]
        if isinstance(value, dict):
            # Keys can be URIs too (WorkspaceEdit.changes).
            return {convert(key): self.walk(item, convert) for key, item in value.items()}
        return value


def read_message(stream):
    """One LSP message from a binary file object, or None at the end."""
    length = None
    while True:
        line = stream.readline()
        if not line:
            return None
        line = line.rstrip(b'\r\n')
        if not line:
            break
        name, _, value = line.partition(b':')
        if name.strip().lower() == b'content-length':
            length = int(value.strip())
    if length is None:
        raise ValueError('LSP message without Content-Length')
    body = stream.read(length)
    if len(body) != length:
        return None
    return json.loads(body)


def write_message(stream, message):
    body = json.dumps(message, ensure_ascii=False, separators=(',', ':')).encode('utf-8')
    stream.write(b'Content-Length: %d\r\n\r\n' % len(body) + body)
    stream.flush()


def trace(enabled, direction, message):
    """One line per message when the configuration sets "trace": true."""
    if enabled:
        what = message.get('method') or ('error' if 'error' in message else 'result')
        log(direction, what, message.get('id', ''))


def serve(connection, config, paths):
    traced = bool(config.get('trace'))
    reader = connection.makefile('rb')
    writer = connection.makefile('wb')
    try:
        request = json.loads(reader.readline())
        name = request['server']
        command = config['servers'].get(name)
        if command is None:
            log('unknown server', name)
            return
        cwd = paths.to_host(request.get('cwd') or '')
        if not os.path.isdir(cwd):
            cwd = os.path.expanduser('~')
        args = request.get('args') or []
        if args:
            done = subprocess.run(command + args, cwd=cwd, capture_output=True)
            writer.write(done.stdout)
            writer.flush()
            log(name, *args, '->', done.returncode)
            return
        log('start', name, 'in', cwd)
        server = subprocess.Popen(command, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE)

        def client_to_server():
            try:
                while (message := read_message(reader)) is not None:
                    if message.get('method') == 'initialize':
                        # The AROS process id means nothing here: a server
                        # that watches its client would exit at once.
                        message.setdefault('params', {})['processId'] = None
                        log('initialize', json.dumps({k: message['params'].get(k)
                                                     for k in ('rootUri', 'rootPath', 'workspaceFolders')}))
                    trace(traced, '->', message)
                    write_message(server.stdin, paths.walk(message, paths.to_host))
            except (OSError, ValueError) as error:
                log('client side:', error)
            finally:
                try:
                    server.stdin.close()
                except OSError:
                    pass

        incoming = threading.Thread(target=client_to_server, daemon=True)
        incoming.start()
        try:
            while (message := read_message(server.stdout)) is not None:
                trace(traced, '<-', message)
                write_message(writer, paths.walk(message, paths.to_aros))
        except (OSError, ValueError) as error:
            log('server side:', error)
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
        log('end', name, server.returncode)
    except (OSError, ValueError, KeyError) as error:
        log('connection:', error)
    finally:
        try:
            connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        connection.close()


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__.strip().splitlines()[2])
    with open(sys.argv[1]) as file:
        config = json.load(file)
    paths = Paths(config.get('paths', []))
    host, _, port = config['listen'].rpartition(':')
    listener = socket.create_server((host, int(port)))
    log('listening on', config['listen'])
    while True:
        connection, peer = listener.accept()
        connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        log('connection from', peer[0])
        threading.Thread(target=serve, args=(connection, config, paths), daemon=True).start()


if __name__ == '__main__':
    main()
