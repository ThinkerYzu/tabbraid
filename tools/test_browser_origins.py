"""Foreground loopback tests against the release API and launcher."""
import fcntl
import io
import json
import os
from pathlib import Path
import select
import socket
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import view

ROOT = Path(__file__).resolve().parents[1]
API = ROOT / 'mrt-api/target/release/mrt-api'
VIEW = [sys.executable, ROOT / 'tools/view.py']
BLOCK = 'blocked by session origin policy'


def listen(sock, host='127.0.0.1'):
    """Listen on a free loopback port; the HTTPS origin a page reaches it at under `host`."""
    sock.bind(('127.0.0.1', 0))
    sock.listen()
    sock.settimeout(3)
    return 'https://%s:%d' % (host, sock.getsockname()[1])


def certificate(tmp):
    """Make a self-signed certificate in `tmp` (cert, key) and return a TLS server context using it."""
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes',
                    '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:127.0.0.1,DNS:localhost',
                    '-addext', 'basicConstraints=critical,CA:FALSE',
                    '-keyout', 'key', '-out', 'cert'], cwd=tmp, capture_output=True, check=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(Path(tmp)/'cert', Path(tmp)/'key')
    return tls


class BrowserOrigins(unittest.TestCase):
    def test_capability(self):
        for policy in ('[]', '["HTTPS://Example.COM:443"]', '["https://[::1]:8443"]',
                       'null', '["http://example.com"]', '["https://*.example.com"]',
                       '["https://user@example.com"]', '["https://example.com/path"]'):
            probe = subprocess.run(VIEW + ['--browser-origins', policy, '--check-browser-origins'],
                                   capture_output=True, timeout=6)
            if policy in ('[]', '["HTTPS://Example.COM:443"]', '["https://[::1]:8443"]'):
                self.assertEqual((probe.returncode, probe.stdout), (0, b'https-origins-v1\n'))
            else:
                self.assertNotEqual(probe.returncode, 0, policy)

    def test_launcher(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {
            'XDG_CACHE_HOME': tmp, 'API_HTTPS_ORIGINS': '["https://wrong.test"]'
        }), patch.object(os, 'execve') as launch:
            args = ['tabbraid', '--profile', tmp + '/fresh', 'https://example.com']
            with patch.object(sys, 'argv', args + ['--browser-origins', '[]']):
                view.main()
                env = launch.call_args.args[2]
                self.assertEqual(env['API_HTTPS_ORIGINS'], '[]')
                self.assertEqual(env['VIEWER_PROXY_RESOURCES'], '1')
            with patch.object(sys, 'argv', args):
                view.main()
                self.assertNotIn('API_HTTPS_ORIGINS', launch.call_args.args[2])
                self.assertNotIn('VIEWER_PROXY_RESOURCES', launch.call_args.args[2])

    def test_profiles(self):
        def launch(*args):
            with patch.object(sys, 'argv', ['tabbraid', '--browser-origins', '[]', *args, 'https://example.com']), \
                 patch.object(os, 'execve') as execve, patch('sys.stderr', new_callable=io.StringIO) as err:
                try:
                    view.main()
                except SystemExit:
                    execve.assert_not_called()
                    return None, err.getvalue()
                return execve.call_args.args[2]['MRT_VIEWER_STORE'], err.getvalue()

        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {
            'XDG_CACHE_HOME': tmp + '/cache', 'XDG_DATA_HOME': tmp + '/data'
        }):
            default = Path(tmp).resolve() / 'data/mini-runtime/profiles/default'
            named = Path(tmp).resolve() / 'named'
            # an empty profile works, the default or a named one
            for profile, args in ((default, []), (named, ['--profile', str(named)])):
                self.assertEqual(launch(*args)[0], str(profile / 'store'))
            for profile in (default, named):
                (profile / 'store').mkdir()
                (profile / 'store/saved.sqlite').write_bytes(b'')
            # with data: only one that --profile names, in either spelling
            store, err = launch()
            self.assertIsNone(store)
            self.assertIn('pass --profile', err)
            for profile in (named, default):
                for args in (['--profile', str(profile)], ['--profile=' + str(profile)]):
                    self.assertEqual(launch(*args)[0], str(profile / 'store'))
            with (named / '.viewer.lock').open('a') as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                store, err = launch('--profile', str(named))
                self.assertIsNone(store)
                self.assertIn('Profile already in use', err)

    def test_saved_cookies(self):
        with tempfile.TemporaryDirectory() as tmp, socket.socket() as allowed, socket.socket() as denied:
            origin, other = listen(allowed), listen(denied, 'localhost')
            tls = certificate(tmp)
            profile = Path(tmp) / 'profile'

            def api(env, requests, *exchanges):
                # `exchanges`: (listener, response) in order; gives the replies and each request's head
                env = dict(env, API_CA=tmp+'/cert')
                heads = []
                with subprocess.Popen([API], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      env=env, cwd=tmp, text=True) as proc:
                    try:
                        for req in requests:
                            print(json.dumps(req), file=proc.stdin, flush=True)
                        for sock, response in exchanges:
                            with sock.accept()[0] as conn:
                                conn.settimeout(3)
                                with tls.wrap_socket(conn, server_side=True) as stream:
                                    heads.append(stream.recv(4096).decode())
                                    stream.sendall((response+'\r\nContent-Length: 0\r\nConnection: close\r\n\r\n').encode())
                        out, _ = proc.communicate(timeout=4)
                    finally:
                        if proc.poll() is None:
                            proc.kill()
                self.assertEqual(proc.returncode, 0)
                self.assertEqual(select.select([denied, allowed], [], [], 0)[0], [])
                return list(map(json.loads, out.splitlines())), heads

            def partition(url):
                site = subprocess.run([API, '--site', url], capture_output=True, text=True, check=True).stdout.strip()
                return dict(origin=url, site=site, top=site)

            def nav(url):
                return dict(partition(url), op='fetch', url=url + '/', navigate=True)

            ok = 'HTTP/1.1 200 OK'
            keep = '; Max-Age=3600; Path=/; Secure; HttpOnly'
            # an ordinary run signs in to both sites
            ordinary = dict(API_STORE=str(profile / 'store'))
            for url, sock, name in ((origin, allowed, 'granted'), (other, denied, 'elsewhere')):
                api(ordinary, [nav(url)], (sock, ok + f'\r\nSet-Cookie: {name}=saved' + keep))
                self.assertIn(f'{name}=saved', api(ordinary, [nav(url)], (sock, ok))[1][0])

            # the launcher's environment for a restricted run on that profile
            with patch.dict(os.environ, {'XDG_CACHE_HOME': tmp + '/cache'}), patch.object(os, 'execve') as execve, \
                 patch.object(sys, 'argv', ['tabbraid', '--browser-origins', json.dumps([origin]),
                                            '--profile', str(profile), origin]):
                view.main()
            env = execve.call_args.args[2]
            restricted = dict(API_STORE=env['MRT_VIEWER_STORE'], API_PROFILE=env['REALSITES_PROFILE'],
                              API_HTTPS_ORIGINS=env['API_HTTPS_ORIGINS'])

            replies, heads = api(restricted, [nav(origin)], (allowed, ok + '\r\nSet-Cookie: granted=refreshed' + keep))
            self.assertEqual(replies[0]['ok']['status'], 200)
            self.assertIn('granted=saved', heads[0])
            # api() checks that nothing connected to the other origin
            self.assertIn(BLOCK, api(restricted, [nav(other)])[0][0]['err'])
            replies, heads = api(restricted, [nav(origin)], (allowed, 'HTTP/1.1 302 Found\r\nLocation: ' + other + '/'))
            self.assertIn(BLOCK, replies[0]['err'])
            # the granted site's refreshed cookie stays in the profile
            self.assertIn('granted=refreshed', heads[0])
            self.assertIn('granted=refreshed', api(ordinary, [nav(origin)], (allowed, ok))[1][0])

    def test_contact(self):
        with tempfile.TemporaryDirectory() as tmp, socket.socket() as allowed, socket.socket() as denied:
            origin, other = listen(allowed), listen(denied)
            tls = certificate(tmp)

            def run(policy, requests, response=None):
                env = dict(API_CA=tmp+'/cert', API_STORE=tmp)
                if policy is not None:
                    env['API_HTTPS_ORIGINS'] = json.dumps(policy)
                with subprocess.Popen([API], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      env=env, cwd=tmp, text=True) as proc:
                    try:
                        for req in requests:
                            print(json.dumps(dict({'op':'fetch', 'origin':origin}, **req)), file=proc.stdin, flush=True)
                        if response:
                            with allowed.accept()[0] as conn:
                                conn.settimeout(3)
                                with tls.wrap_socket(conn, server_side=True) as stream:
                                    self.assertIn(b'GET /', stream.recv(4096))
                                    stream.sendall((response+'\r\nContent-Length: 0\r\n\r\n').encode())
                        out, _ = proc.communicate(timeout=4)
                        self.assertEqual(proc.returncode, 0)
                        self.assertEqual(select.select([denied, allowed], [], [], 0)[0], [])
                        replies = list(map(json.loads, out.splitlines()))
                        self.assertEqual(len(replies), len(requests))
                        return replies
                    finally:
                        if proc.poll() is None:
                            proc.kill()

            nav = [dict(url=origin, navigate=True)]
            ok = 'HTTP/1.1 200 OK'
            self.assertEqual(run([origin], nav, ok)[0]['ok']['status'], 200)
            redirect = 'HTTP/1.1 302 Found\r\nLocation: ' + other
            self.assertIn(BLOCK, run([origin], nav, redirect)[0]['err'])
            cases = [dict(url=other, **opts) for opts in (
                {}, dict(navigate=True), dict(navigate=True, frame=True), dict(script=True),
                dict(script=True, dest='worker'), dict(dest='style'), dict(method='PUT'))]
            cases.append(dict(url=origin.replace('https:', 'http:')))
            for reply in run([origin], cases):
                self.assertIn(BLOCK, reply['err'])
            for scheme in ('ws', 'wss'):
                ws = dict(op='ws', call='open', url=origin.replace('https', scheme))
                self.assertEqual(run([origin], [ws])[0]['ok']['throws']['name'], 'SecurityError')
            self.assertIn(BLOCK, run([], nav)[0]['err'])
            self.assertEqual(run(None, nav, ok)[0]['ok']['status'], 200)


if __name__ == '__main__':
    unittest.main()
