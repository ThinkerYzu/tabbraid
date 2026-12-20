"""Foreground loopback tests against the release API and launcher."""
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
                with self.assertRaises(SystemExit), patch.object(sys, 'stderr'):
                    view.main()
                launch.assert_called_once()
            with patch.object(sys, 'argv', args):
                view.main()
                self.assertNotIn('API_HTTPS_ORIGINS', launch.call_args.args[2])
                self.assertNotIn('VIEWER_PROXY_RESOURCES', launch.call_args.args[2])

    def test_contact(self):
        with tempfile.TemporaryDirectory() as tmp, socket.socket() as allowed, socket.socket() as denied:
            def listen(sock):
                sock.bind(('127.0.0.1', 0))
                sock.listen()
                sock.settimeout(3)
                return 'https://127.0.0.1:%d' % sock.getsockname()[1]

            origin, other = listen(allowed), listen(denied)
            subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes',
                            '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:127.0.0.1',
                            '-addext', 'basicConstraints=critical,CA:FALSE',
                            '-keyout', 'key', '-out', 'cert'], cwd=tmp, capture_output=True, check=True)
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.load_cert_chain(Path(tmp)/'cert', Path(tmp)/'key')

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
