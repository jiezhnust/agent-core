"""Regression: incomplete TLS/HTTP clients must not block other clients."""
import http.client
import http.server
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import threading
import unittest

from tls_frontend import TlsServer


class HealthHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        body = b'{"ok":true}'
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class TlsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        root = Path(cls.directory.name)
        cert, key = root / 'cert.pem', root / 'key.pem'
        subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes',
                        '-days', '1', '-subj', '/CN=localhost', '-addext',
                        'subjectAltName=DNS:localhost', '-keyout', str(key), '-out', str(cert)],
                       check=True, capture_output=True, timeout=20)
        cls.server_context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        cls.server_context.load_cert_chain(cert, key)
        cls.client_context = ssl.create_default_context(cafile=str(cert))

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def setUp(self):
        self.server = TlsServer(('127.0.0.1', 0), HealthHandler, self.server_context,
                                handshake_timeout=0.4, request_timeout=0.4)
        self.worker = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.worker.start()
        self.port = self.server.server_address[1]

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join()

    def health(self):
        connection = http.client.HTTPSConnection('localhost', self.port,
                                                 context=self.client_context, timeout=2)
        connection.request('GET', '/health')
        response = connection.getresponse()
        self.assertEqual(response.status, 200)
        self.assertEqual(response.read(), b'{"ok":true}')
        connection.close()

    def test_incomplete_tls_does_not_block_health_and_times_out(self):
        with socket.create_connection(('127.0.0.1', self.port), timeout=2) as stalled:
            self.health()
            self.assertEqual(stalled.recv(1), b'')
        self.health()  # Worker cleanup must leave the listener usable.

    def test_incomplete_http_headers_do_not_block_health_and_time_out(self):
        raw = socket.create_connection(('127.0.0.1', self.port), timeout=2)
        with self.client_context.wrap_socket(raw, server_hostname='localhost') as stalled:
            stalled.sendall(b'GET /health HTTP/1.1\r\nHost: localhost\r\n')
            self.health()
            self.assertEqual(stalled.recv(1), b'')
        self.health()


if __name__ == '__main__':
    unittest.main()
