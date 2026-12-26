"""Small TLS frontend. Agent logic lives in the Rust server host."""
import http.client
import http.server
import ssl
import os

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def forward(self):
        if self.headers.get('Transfer-Encoding'):
            self.send_error(400)
            return
        try:
            length = int(self.headers.get('Content-Length', '0'))
            if not 0 <= length <= 32768:
                raise ValueError()
        except ValueError:
            self.send_error(413)
            return
        self.connection.settimeout(15)
        body = self.rfile.read(length)
        if len(body) != length:
            self.send_error(400)
            return
        connection = http.client.HTTPConnection('127.0.0.1', 18080, timeout=150)
        try:
            connection.request(self.command, self.path, body, {
                'Authorization': self.headers.get('Authorization', ''),
                'Content-Type': 'application/json',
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

    do_GET = forward
    do_POST = forward

if __name__ == '__main__':
    server = http.server.ThreadingHTTPServer(('0.0.0.0', 443), Handler)
    server.daemon_threads = True
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_cert_chain(os.environ['AGENT_CERT'], os.environ['AGENT_CERT_KEY'])
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    server.serve_forever()
