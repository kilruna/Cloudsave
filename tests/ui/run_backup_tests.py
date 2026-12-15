#!/usr/bin/python3
"""Native backup QA. Run under Xvfb with only loopback networking (see README)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import quote, unquote, urlsplit

import run_ui_tests as gtk


def save(name, value):
    (gtk.OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n')


class WebDAV(BaseHTTPRequestHandler):
    """Minimal loopback fixture. Two gates let GTK observe real in-flight work."""

    def log_message(self, *_):
        pass

    def reply(self, status, body=b''):
        self.send_response(status)
        self.send_header('Content-Length', str(len(body)))
        if status == 207:
            self.send_header('Content-Type', 'application/xml')
        self.end_headers()
        self.wfile.write(body)

    def local(self, url):
        path = (self.server.root / unquote(urlsplit(url).path).lstrip('/')).resolve()
        if not path.is_relative_to(self.server.root / 'dav'):
            raise ValueError(url)
        return path

    def dispatch(self):
        srv = self.server
        path = self.local(self.path)
        method = self.command
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        dest = self.local(self.headers['Destination']) if method == 'MOVE' else path
        srv.events.append((method, str(dest.relative_to(srv.root))))
        if method in srv.gates and not srv.gates[method].wait(20):
            return self.reply(503)
        if method == 'MKCOL':
            path.mkdir(exist_ok=True)
            return self.reply(201)
        if method == 'PUT':
            if path.exists() and self.headers.get('If-None-Match') == '*':
                return self.reply(412)
            path.write_bytes(body)
            return self.reply(201)
        if not path.exists():
            return self.reply(404)
        if method == 'MOVE':
            path.replace(dest)
            return self.reply(201)
        if method == 'DELETE':
            path.unlink()
            return self.reply(204)
        if method == 'GET':
            return self.reply(200, path.read_bytes())
        xml = ['<D:multistatus xmlns:D="DAV:">']
        for item in [path, *path.iterdir()]:
            href = '/' + quote(item.relative_to(srv.root).as_posix())
            resource = ''
            if item.is_dir():
                href += '/'
                resource = '<D:collection/>'
            xml.append(f'<D:response><D:href>{href}</D:href><D:propstat><D:prop>'
                       f'<D:resourcetype>{resource}</D:resourcetype>'
                       f'<D:getcontentlength>{item.stat().st_size}</D:getcontentlength>'
                       '</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>')
        return self.reply(207, (''.join(xml) + '</D:multistatus>').encode())

    do_MKCOL = do_PUT = do_MOVE = do_DELETE = do_GET = do_PROPFIND = dispatch


def local_target(path):
    return f'type="local"\npath={json.dumps(str(path))}\n'


def config(profile, folders, targets, extra=''):
    paths = json.dumps([str(p) for p in folders])
    endpoints = ''.join('[[targets]]\n' + t for t in targets)
    profile.cfg.parent.mkdir(exist_ok=True, parents=True)
    profile.cfg.write_text(f'folders={paths}\n{endpoints}[settings]\nsync_mode="backup"\n'
                           'run_in_background=false\nautostart=false\n' + extra)


def cli(profile, success=True):
    env = dict(os.environ, HOME=str(profile.root / 'home'),
               XDG_CONFIG_HOME=str(profile.root / 'config'), XDG_STATE_HOME=str(profile.root / 'state'),
               XDG_DATA_HOME=str(profile.root / 'data'), XDG_CACHE_HOME=str(profile.root / 'cache'))
    result = subprocess.run([gtk.BINARY.with_name('cloudsave-cli'), 'sync', profile.cfg],
                            env=env, capture_output=True, timeout=30, text=True)
    with (gtk.OUT / (profile.name + '.log')).open('a') as log:
        print(result.returncode, result.stdout, result.stderr, file=log)
    assert result.returncode == (0 if success else 1), result
    return result.stdout


def cli_check(_):
    profile = gtk.UI('cli', home_dirs=['Quelle'])
    cli(profile, False)
    first, second = profile.root / 'first', profile.root / 'second'
    first.mkdir()
    second.mkdir()
    source = profile.root / 'home/Quelle'
    config(profile, [source], [local_target(first), local_target(second)], 'auto_sync=false\n')
    file = source / 'save'
    file.write_bytes(b'old')
    assert '2 hochgeladen' in cli(profile)
    assert '0 hochgeladen' in cli(profile)
    second.rename(profile.root / 'offline')
    second.write_bytes(b'blocked')
    file.write_bytes(b'updated')
    cli(profile, False)
    assert (first / 'Quelle/save').read_bytes() == b'updated'
    assert (profile.root / 'offline/Quelle/save').read_bytes() == b'old'
    second.unlink()
    (profile.root / 'offline').rename(second)
    assert '1 hochgeladen' in cli(profile)
    assert all((p / 'Quelle/save').read_bytes() == b'updated' for p in (first, second))


def verify(server):
    app = gtk.UI('verification', home_dirs=['Quelle/sub'])
    src, dst = app.root / 'home/Quelle', server.root / 'dav/Quelle'
    config(app, [src], [server.target], 'auto_sync=true\n')
    (src / 'a').write_bytes(b'first')
    (src / 'sub/b').write_bytes(b'second')
    with app:
        assert app.idle()
        assert (dst / 'a').read_bytes() == b'first' and (dst / 'sub/b').read_bytes() == b'second'
    server.events.clear()
    with app:
        assert app.idle()
        assert gtk.eventually(lambda: any('Live-Sync aktiv' in s for s in app.labels()))
        assert ('GET', 'dav/.cloudsave/folders.toml') in server.events, server.events
        assert not any(m in ('PROPFIND', 'PUT') for m, _ in server.events)
        assert not any(m == 'GET' and p.startswith('dav/Quelle/') for m, p in server.events)
        (src / 'a').write_bytes(b'new content')
        assert gtk.eventually(lambda: (dst / 'a').read_bytes() == b'new content', 12)
        assert app.idle()
        assert not any(m == 'PROPFIND' for m, _ in server.events)
        assert not any(m == 'GET' and p.startswith('dav/Quelle/') for m, p in server.events)
        assert [p for m, p in server.events if m == 'MOVE'] == ['dav/Quelle/a']
        save('automatic.json', server.events)
        server.events.clear()
        (dst / 'a').unlink()
        (dst / 'sub/b').write_bytes(b's')
        server.gates['PROPFIND'].clear()
        app.click('Jetzt synchronisieren')
        try:
            assert gtk.eventually(lambda: '0/2 Zielordner geprüft' in app.labels()), app.labels()
            app.snapshot('checking')
        finally:
            server.gates['PROPFIND'].set()
        assert app.idle()
        assert (dst / 'a').read_bytes() == b'new content' and (dst / 'sub/b').read_bytes() == b'second'
        assert sorted(p for m, p in server.events if m == 'PROPFIND') == ['dav/Quelle', 'dav/Quelle/sub']
        app.snapshot('repaired')


def pause(server):
    app = gtk.UI('pause', home_dirs=['Quelle'])
    src, dst = app.root / 'home/Quelle', server.root / 'dav/Quelle'
    config(app, [src], [server.target], 'auto_sync=false\n')
    for n in range(12):
        (src / str(n)).write_text(str(n))
    server.gates['PUT'].clear()
    with app:
        app.click('Jetzt synchronisieren')
        try:
            assert gtk.eventually(lambda: any(m == 'PUT' for m, _ in server.events))
            app.click('Pausieren')
        finally:
            server.gates['PUT'].set()
        assert gtk.eventually(lambda: 'Auftrag pausiert' in app.labels()), app.labels()
        app.snapshot('paused')
        count = len(list(dst.iterdir()))
        time.sleep(1)
        assert 0 < count < 12 and len(list(dst.iterdir())) == count, count
        app.click('Fortsetzen')
        assert app.idle()
        assert all((dst / str(n)).read_text() == str(n) for n in range(12))
        app.snapshot('finished')
        return dict(paused_after=count, completed=12)


def digest(path):
    return [path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest()]


def restore_into_empty_folder(name, target, count):
    app = gtk.UI(name)
    config(app, [], [target], 'auto_sync=false\n[settings.pending_recovery]\n' + target)
    output = app.root / 'restored'
    output.mkdir()
    with app:
        assert gtk.eventually(lambda: 'Bestehende Sicherung gefunden' in app.labels()), app.labels()
        app.set_active('GtkCheckButton', True, 'In einen separaten Ordner wiederherstellen')
        gtk.recovery_choose(app, output)
        app.click('Ausgewählte Ordner wiederherstellen')
        assert gtk.eventually(lambda: 'Zur Übersicht' in app.labels()), app.labels()
        expected = '1 Datei' if count == 1 else f'{count} Dateien'
        assert any(s.startswith(f'{expected} wiederhergestellt') for s in app.labels()), app.labels()
        app.snapshot('complete')
    return output


def same_size(server):
    local = server.root / 'local'
    local.mkdir()
    targets = {'local': local_target(local), 'webdav': server.target}
    app = gtk.UI('same-size', home_dirs=['Quelle'])
    src = app.root / 'home/Quelle/file'
    config(app, [src.parent], targets.values(), 'auto_sync=false\n')
    src.write_bytes(b'correct')
    original = digest(src)
    cli(app)
    copies = {'local': local / 'Quelle/file', 'webdav': server.root / 'dav/Quelle/file'}
    for dst in copies.values():
        assert digest(src) == digest(dst)
        dst.write_bytes(b'Correct')
        assert src.stat().st_size == dst.stat().st_size and digest(src) != digest(dst)
    with app:
        # Stop the first check while the server is holding the file open.
        # WebDAV is the second target, so the local copy should already be repaired.
        server.gates['GET'] = threading.Event()
        try:
            app.click('Jetzt synchronisieren')
            assert gtk.eventually(lambda: any('Inhalt prüfen' in s for s in app.labels())), app.labels()
            app.snapshot('checking')
            app.click('Abbrechen')
        finally:
            server.gates['GET'].set()
        assert app.idle() and 'Sync abgebrochen' in app.labels(), app.labels()
        assert digest(copies['local']) == original
        assert copies['webdav'].read_bytes() == b'Correct'
        app.click('Jetzt synchronisieren')
        assert app.idle()
        app.snapshot('after-check')
        assert digest(src) == original
        observation = dict(source=original, labels=app.labels())
    for kind, target in targets.items():
        repaired = digest(copies[kind])
        restored = digest(restore_into_empty_folder('changed-' + kind, target, 1) / 'Quelle/file')
        observation[kind] = dict(target=repaired, restored=restored,
                                 matches_source=original == repaired == restored)
    return observation


def inventory(root):
    return {str(p.relative_to(root)): digest(p) for p in sorted(root.rglob('*')) if p.is_file()}


def recovery(server):
    old = gtk.UI('backup', home_dirs=['Daten/Teil', 'Bilder', 'Leer'])
    home = old.root / 'home'
    backup = server.root / 'local'
    backup.mkdir()
    targets = {'local': local_target(backup), 'webdav': server.target}
    config(old, [home / x for x in ('Daten', 'Bilder', 'Leer')], targets.values(),
           'auto_sync=false\nexclude_patterns=["*.tmp"]\n')
    (home / 'Daten/Teil/Über uns.txt').write_text('alt')
    (home / 'Daten/save.bin').write_bytes(bytes(range(256)) * 1024)
    (home / 'Bilder/save.bin').write_bytes(b'keep me')
    (home / 'Bilder/empty').touch()
    expected = inventory(home)
    (home / 'Daten/exclude.tmp').write_bytes(b'excluded')
    cli(old)
    changed = 'Daten/Teil/Über uns.txt'
    (home / changed).write_text('geändert')
    expected[changed] = digest(home / changed)
    (home / 'Bilder/save.bin').unlink()
    cli(old)
    save('expected.json', expected)
    # This directory was allocated by UI via mkdtemp. Only the two backups survive.
    shutil.rmtree(old.root)
    failures = {}
    for kind, target in targets.items():
        try:
            output = restore_into_empty_folder('restore-' + kind, target, len(expected))
            actual = inventory(output)
            save(kind + '.json', actual)
            diff = dict(missing=sorted(expected.keys() - actual.keys()),
                        extra=sorted(actual.keys() - expected.keys()),
                        changed=sorted(k for k in expected.keys() & actual.keys() if expected[k] != actual[k]),
                        missing_empty_folder=not (output / 'Leer').is_dir())
            save(kind + '-diff.json', diff)
            assert not any(diff.values()), diff
        except Exception:
            failures[kind] = traceback.format_exc()
    assert not failures, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__ or not os.environ.get('TMPDIR') or not gtk.Gdk.Display.get_default():
        parser.error('Requires assertions, private TMPDIR and Xvfb')
    gtk.BINARY = args.binary.resolve(strict=True)
    gtk.OUT = args.output.resolve()
    gtk.OUT.mkdir(parents=True, exist_ok=False)
    os.environ['CLOUDSAVE_WEBDAV_PASSWORD'] = 'fixture'
    gtk.run('cc', '-std=c11', '-shared', '-fPIC', '-O2', '-o', str(gtk.HERE / 'gtk_qa_bridge.so'),
            str(gtk.HERE / 'gtk_qa_bridge.c'), '-ldl')
    results = {}
    for case in (cli_check, verify, pause, recovery, same_size):
        with ThreadingHTTPServer(('127.0.0.1', 0), WebDAV) as server:
            server.root = Path(tempfile.mkdtemp(dir=os.environ['TMPDIR'])).resolve()
            (server.root / 'dav').mkdir()
            server.target = f'type="webdav"\nurl="http://127.0.0.1:{server.server_port}/dav"\nuser="qa"\n'
            server.events = []
            server.gates = {m: threading.Event() for m in ['PROPFIND', 'PUT']}
            for gate in server.gates.values():
                gate.set()
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                detail = case(server)
                status = 'PASS'
                if case == same_size and any(not detail[k]['matches_source'] for k in ('local', 'webdav')):
                    status = 'FINDING'
                results[case.__name__] = dict(status=status, detail=detail)
            except Exception:
                results[case.__name__] = dict(status='FAIL', error=traceback.format_exc())
            finally:
                for gate in server.gates.values():
                    gate.set()
                server.shutdown()
                thread.join()
            save(case.__name__ + '-requests.json', server.events)
            save('results.json', results)
            print(case.__name__, results[case.__name__], flush=True)
    return int(any(r['status'] != 'PASS' for r in results.values()))


if __name__ == '__main__':
    raise SystemExit(main())
