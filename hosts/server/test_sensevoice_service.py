"""Transport validation tests; no model download or real inference needed."""
import http.client
import http.server
import json
import os
import threading
import unittest
from unittest.mock import patch

from sensevoice_service import Handler, MAX_AUDIO, validate_audio


class AsrTests(unittest.TestCase):
    def test_pcm_conversion_and_invalid_frames(self):
        self.assertEqual(validate_audio(b'\x00\x80\xff\x7f').tolist(), [-1.0, 32767 / 32768])
        for data in (b'', b'x', b'x' * (MAX_AUDIO + 2)):
            with self.assertRaises(ValueError):
                validate_audio(data)

    def test_rejects_unauthorized_invalid_type_and_oversize_before_inference(self):
        with patch.dict(os.environ, {'AGENT_TOKEN': 'unit-test-token'}):
            server = http.server.HTTPServer(('127.0.0.1', 0), Handler)
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                cases = [({}, '4', 'audio/pcm', 401),
                         ({'Authorization': 'Bearer unit-test-token'}, str(MAX_AUDIO + 2), 'audio/pcm', 400),
                         ({'Authorization': 'Bearer unit-test-token'}, '4', 'application/json', 400)]
                for headers, length, content_type, expected in cases:
                    with self.subTest(expected=expected, content_type=content_type):
                        connection = http.client.HTTPConnection(*server.server_address, timeout=3)
                        connection.putrequest('POST', '/asr')
                        connection.putheader('Content-Length', length)
                        connection.putheader('Content-Type', content_type)
                        for key, value in headers.items():
                            connection.putheader(key, value)
                        connection.endheaders()
                        response = connection.getresponse()
                        self.assertEqual(response.status, expected)
                        self.assertFalse(json.loads(response.read())['ok'])
                        connection.close()
            finally:
                server.shutdown()
                server.server_close()
                worker.join()


if __name__ == '__main__':
    unittest.main()
