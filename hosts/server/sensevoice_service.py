"""Loopback-only SenseVoiceSmall worker. PCM is processed in memory, never saved."""
import hmac
import http.server
import json
import os
from pathlib import Path
import time
import asyncio
import threading

import numpy as np
import sherpa_onnx

MAX_AUDIO = 16000 * 2 * 60  # 60 seconds, mono signed PCM16 little-endian


def validate_audio(data):
    if not data or len(data) > MAX_AUDIO or len(data) % 2:
        raise ValueError('Expected 1–60 seconds of 16 kHz mono PCM16 audio')
    return np.frombuffer(data, dtype='<i2').astype(np.float32) / 32768.0


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, value):
        body = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json; charset=utf-8')
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if not hmac.compare_digest(self.headers.get('Authorization', ''),
                                   'Bearer ' + os.environ['AGENT_TOKEN']):
            self.reply(401, {'ok': False, 'error': 'Unauthorized'})
            return
        if self.path != '/asr':
            self.reply(404, {'ok': False, 'error': 'Not found'})
            return
        try:
            lengths = self.headers.get_all('Content-Length', [])
            if self.headers.get('Transfer-Encoding') or len(lengths) != 1:
                raise ValueError('Content-Length required')
            length = int(lengths[0])
            if not 0 < length <= MAX_AUDIO:
                raise ValueError('Audio exceeds 60 second limit')
            if self.headers.get_content_type() != 'audio/pcm':
                raise ValueError('Expected audio/pcm at 16 kHz, mono, PCM16 little-endian')
            self.connection.settimeout(15)
            data = self.rfile.read(length)
            if len(data) != length:
                raise ValueError('Incomplete audio')
            audio = validate_audio(data)
        except (ValueError, OSError) as error:
            self.reply(400, {'ok': False, 'error': str(error)})
            return
        try:
            start = time.perf_counter()
            with self.server.inference_lock:
                stream = self.server.recognizer.create_stream()
                stream.accept_waveform(16000, audio)
                self.server.recognizer.decode_stream(stream)
            self.reply(200, {'ok': True, 'text': stream.result.text,
                             'engine': 'SenseVoiceSmall',
                             'decode_seconds': round(time.perf_counter() - start, 3)})
        except Exception:
            self.reply(500, {'ok': False, 'error': 'Speech recognition failed'})


if __name__ == '__main__':
    root = Path(os.environ.get('SENSEVOICE_MODEL', '/opt/sensevoice-test/model'))
    recognizer = sherpa_onnx.OfflineRecognizer.from_sense_voice(
        model=str(root / 'model.int8.onnx'), tokens=str(root / 'tokens.txt'),
        num_threads=1, use_itn=True, provider='cpu')
    server = http.server.HTTPServer(('127.0.0.1', 18081), Handler)
    server.recognizer = recognizer
    server.inference_lock = threading.Lock()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    from sensevoice_stream import StreamingAsr
    asyncio.run(StreamingAsr(recognizer, root, server.inference_lock).run())
