"""Utterance lifecycle tests without loading recognition models."""
import asyncio
import json
from pathlib import Path
import threading
import unittest
from unittest.mock import Mock

import numpy as np

from sensevoice_stream import StreamingAsr


class Socket:
    def __init__(self, frames):
        self.frames = iter(frames)
        self.events = []

    async def recv(self):
        return next(self.frames)

    async def send(self, data):
        self.events.append(json.loads(data))


class StreamingTests(unittest.IsolatedAsyncioTestCase):
    def service(self, endpoint=False):
        service = StreamingAsr(None, Path('.'), threading.Lock())
        vad = Mock()
        vad.empty.return_value = not endpoint
        vad.is_speech_detected.return_value = endpoint
        vad.front.samples = np.zeros(1600, dtype=np.float32)
        service.new_vad = Mock(return_value=vad)
        service.decode = Mock(return_value='Recognized speech')
        return service, vad

    async def test_vad_endpoint_stops_capture_before_final_transcript(self):
        service, _ = self.service(endpoint=True)
        socket = Socket([b'\0' * 3200])
        await service.handle(socket)
        self.assertEqual([x['type'] for x in socket.events], ['ready', 'endpoint', 'final'])
        self.assertEqual(socket.events[-1]['text'], 'Recognized speech')
        self.assertFalse(service.busy)

    async def test_no_speech_and_invalid_frames_never_call_asr(self):
        for frames in ([b'\0' * 32000] * 10, [b'x'], ['{"type":"unexpected"}']):
            service, _ = self.service()
            socket = Socket(frames)
            await service.handle(socket)
            self.assertEqual(socket.events[-1]['type'], 'error')
            service.decode.assert_not_called()
            self.assertFalse(service.busy)

    async def test_manual_finish_flushes_vad(self):
        service, vad = self.service(endpoint=True)
        socket = Socket(['{"type":"finish"}'])
        await service.handle(socket)
        vad.flush.assert_called_once()
        self.assertEqual(socket.events[-1]['type'], 'final')

    async def test_concurrent_session_is_rejected(self):
        service, _ = self.service()
        service.busy = True
        socket = Socket([])
        await service.handle(socket)
        self.assertEqual(socket.events[0]['type'], 'error')
        service.new_vad.assert_not_called()

    async def test_cancellation_releases_busy_slot(self):
        service, _ = self.service()
        socket = Socket([])
        async def cancelled():
            raise asyncio.CancelledError()
        socket.recv = cancelled
        with self.assertRaises(asyncio.CancelledError):
            await service.handle(socket)
        self.assertFalse(service.busy)


if __name__ == '__main__':
    unittest.main()
