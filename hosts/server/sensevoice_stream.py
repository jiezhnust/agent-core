"""One-utterance PCM streaming with sherpa-ONNX Silero VAD."""
import asyncio
import hmac
import json
import os
import time

import numpy as np
import sherpa_onnx
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed


class StreamingAsr:
    def __init__(self, recognizer, model_root, inference_lock):
        self.recognizer = recognizer
        self.model_root = model_root
        self.inference_lock = inference_lock
        self.busy = False

    def new_vad(self):
        config = sherpa_onnx.VadModelConfig()
        config.silero_vad.model = str(self.model_root / 'silero_vad.onnx')
        config.silero_vad.threshold = 0.5
        config.silero_vad.min_silence_duration = 1.0
        config.silero_vad.min_speech_duration = 0.25
        config.silero_vad.max_speech_duration = 60
        config.sample_rate = 16000
        config.num_threads = 1
        return sherpa_onnx.VoiceActivityDetector(config, buffer_size_in_seconds=65)

    def decode(self, samples):
        with self.inference_lock:
            stream = self.recognizer.create_stream()
            stream.accept_waveform(16000, samples)
            self.recognizer.decode_stream(stream)
            return stream.result.text

    async def handshake(self, connection, request):
        if request.path != '/asr/stream':
            return connection.respond(404, 'Not found\n')
        if not hmac.compare_digest(request.headers.get('Authorization', ''),
                                   'Bearer ' + os.environ['AGENT_TOKEN']):
            return connection.respond(401, 'Unauthorized\n')

    async def handle(self, socket):
        if self.busy:
            await socket.send(json.dumps({'type': 'error', 'error': 'Speech service busy; please retry'}))
            return
        self.busy = True
        try:
            vad = self.new_vad()
            await socket.send(json.dumps({'type': 'ready'}))
            samples_received = 0
            speech_seen = False
            started = time.monotonic()
            while time.monotonic() - started < 70:
                message = await asyncio.wait_for(socket.recv(), timeout=10)
                finished = False
                if isinstance(message, str):
                    if json.loads(message) != {'type': 'finish'}:
                        raise ValueError('Unsupported speech command')
                    vad.flush()
                    finished = True
                else:
                    if not message or len(message) % 2 or len(message) > 32768:
                        raise ValueError('Invalid PCM16 frame')
                    samples_received += len(message) // 2
                    if samples_received > 16000 * 60:
                        raise ValueError('Recording exceeds 60 seconds')
                    samples = np.frombuffer(message, dtype='<i2').astype(np.float32) / 32768.0
                    vad.accept_waveform(samples)
                    speech_seen |= vad.is_speech_detected() or not vad.empty()
                if not vad.empty():
                    samples = np.array(vad.front.samples, dtype=np.float32, copy=True)
                    vad.pop()
                    await socket.send(json.dumps({'type': 'endpoint'}))
                    start = time.perf_counter()
                    text = await asyncio.to_thread(self.decode, samples)
                    await socket.send(json.dumps({'type': 'final', 'ok': True, 'text': text,
                                                   'engine': 'SenseVoiceSmall',
                                                   'decode_seconds': round(time.perf_counter() - start, 3)},
                                                  ensure_ascii=False))
                    return
                if finished or (not speech_seen and samples_received >= 16000 * 10):
                    raise ValueError('No speech detected; please retry')
            raise ValueError('Recording timed out')
        except ConnectionClosed:
            pass
        except (ValueError, asyncio.TimeoutError) as error:
            try:
                await socket.send(json.dumps({'type': 'error', 'error': str(error) or 'Audio connection timed out'}))
            except ConnectionClosed:
                pass
        except Exception:
            try:
                await socket.send(json.dumps({'type': 'error', 'error': 'Speech recognition failed'}))
            except ConnectionClosed:
                pass
        finally:
            self.busy = False

    async def run(self):
        async with serve(self.handle, '127.0.0.1', 18082, process_request=self.handshake,
                         max_size=32768, max_queue=8, compression=None,
                         open_timeout=10, close_timeout=2, ping_interval=20, ping_timeout=10):
            await asyncio.Future()
