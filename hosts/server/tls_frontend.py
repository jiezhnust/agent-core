"""Small TLS frontend. Agent logic lives in the Rust server host."""
import http.client
import http.server
import ssl
import os
import hmac
import select
import socket
import time
import threading


class TlsServer(http.server.ThreadingHTTPServer):
    """Accept TCP promptly; slow TLS or HTTP clients only occupy a bounded worker."""
    daemon_threads = True
    request_queue_size = 64

    def __init__(self, address, handler, context, handshake_timeout=5, request_timeout=15,
                 max_connections=32):
        self.context = context
        self.handshake_timeout = handshake_timeout
        self.request_timeout = request_timeout
        self.slots = threading.BoundedSemaphore(max_connections)
        super().__init__(address, handler)

    def process_request(self, request, client_address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, client_address)
        except Exception:
            self.slots.release()
            raise

    def process_request_thread(self, request, client_address):
        secured = None
        try:
            request.settimeout(self.handshake_timeout)
            secured = self.context.wrap_socket(request, server_side=True)
            secured.settimeout(self.request_timeout)
            self.finish_request(secured, client_address)
        except OSError:
            # Includes incomplete TLS handshakes, HTTP header timeouts, and resets.
            pass
        except Exception:
            self.handle_error(secured or request, client_address)
        finally:
            self.shutdown_request(secured or request)
            self.slots.release()

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def forward(self):
        if self.command == 'GET' and self.path == '/devices/phone/tunnel':
            self.stream_audio(port=18083, path='/devices/phone/tunnel', lifetime=None)
            return
        if self.command == 'GET' and self.path == '/asr/stream':
            self.stream_audio()
            return
        asr = self.command == 'POST' and self.path == '/asr'
        if asr and not hmac.compare_digest(self.headers.get('Authorization', ''),
                                          'Bearer ' + os.environ['AGENT_TOKEN']):
            self.send_error(401)
            return
        if self.headers.get('Transfer-Encoding'):
            self.send_error(400)
            return
        try:
            lengths = self.headers.get_all('Content-Length', ['0'])
            if len(lengths) != 1:
                raise ValueError()
            length = int(lengths[0])
            if not 0 <= length <= (1920000 if asr else 32768):
                raise ValueError()
        except ValueError:
            self.send_error(413)
            return
        self.connection.settimeout(15)
        body = self.rfile.read(length)
        if len(body) != length:
            self.send_error(400)
            return
        # Host run budget 180s + at most one 50s action + one 50s cleanup.
        connection = http.client.HTTPConnection('127.0.0.1', 18081 if asr else 18080, timeout=40 if asr else 310)
        try:
            connection.request(self.command, self.path, body, {
                'Authorization': self.headers.get('Authorization', ''),
                'Content-Type': self.headers.get('Content-Type', 'application/json'),
            })
            response = connection.getresponse()
            data = response.read(4 * 1024 * 1024)
            self.send_response(response.status)
            self.send_header('Content-Type', 'application/json; charset=utf-8')
            self.send_header('Cache-Control', 'no-store')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except (OSError, http.client.HTTPException):
            self.send_error(502)
        finally:
            connection.close()

    def stream_audio(self, port=18082, path='/asr/stream', lifetime=80):
        # Tunnel WebSocket frames; protocol validation remains in websockets.
        self.protocol_version = 'HTTP/1.1'
        if not hmac.compare_digest(self.headers.get('Authorization', ''),
                                   'Bearer ' + os.environ['AGENT_TOKEN']):
            self.send_error(401)
            return
        if self.headers.get('Upgrade', '').lower() != 'websocket':
            self.send_error(400)
            return
        self.close_connection = True
        try:
            with socket.create_connection(('127.0.0.1', port), timeout=5) as backend:
                headers = [f'GET {path} HTTP/1.1', f'Host: 127.0.0.1:{port}',
                           'Upgrade: websocket', 'Connection: Upgrade']
                for key in ('Sec-WebSocket-Key', 'Sec-WebSocket-Version', 'Authorization'):
                    headers.append(f'{key}: {self.headers.get(key, "")}')
                backend.sendall(('\r\n'.join(headers) + '\r\n\r\n').encode('latin-1'))
                self.connection.settimeout(10)
                backend.settimeout(10)
                deadline = time.monotonic() + lifetime if lifetime is not None else None
                while deadline is None or time.monotonic() < deadline:
                    if self.connection.pending():
                        readable = [self.connection]
                    else:
                        readable, _, _ = select.select([self.connection, backend], [], [], 1)
                    for source in readable:
                        data = source.recv(32768)
                        if not data:
                            return
                        target = backend if source is self.connection else self.connection
                        target.sendall(data)
        except OSError:
            return

    do_GET = forward
    do_POST = forward

if __name__ == '__main__':
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_cert_chain(os.environ['AGENT_CERT'], os.environ['AGENT_CERT_KEY'])
    server = TlsServer(('0.0.0.0', 443), Handler, tls)
    server.serve_forever()
