"""Single-owner phone HDC reverse tunnel; HDC is exposed on loopback only.

The phone dials out over authenticated WSS and relays one HDC TCP stream.
Neither HDC nor UI-test RPC needs a public listening port.
"""
import asyncio
import contextlib
import hmac
import json
import logging
import os
import struct

from websockets.asyncio.server import serve

log = logging.getLogger('phone-tunnel')


class PhoneTunnel:
    def __init__(self, token):
        self.token = token
        self.phone = None
        self.writer = None
        self.ready = None
        self.stream = 0

    async def local_client(self, reader, writer):
        if self.phone is None or self.writer is not None:
            writer.close()
            await writer.wait_closed()
            return
        phone = self.phone
        self.stream = self.stream % 0xffffffff + 1
        stream = self.stream
        self.writer = writer
        ready = self.ready = asyncio.get_running_loop().create_future()
        try:
            await phone.send(json.dumps({'type': 'open', 'id': stream}))
            await asyncio.wait_for(ready, 8)
            while data := await reader.read(65536):
                await phone.send(struct.pack('!I', stream) + data)
        except Exception as error:
            log.info('HDC stream ended: %s', type(error).__name__)
        finally:
            if self.writer is writer:
                self.writer = None
                self.ready = None
                with contextlib.suppress(Exception):
                    await phone.send(json.dumps({'type': 'close', 'id': stream}))
            writer.close()
            with contextlib.suppress(OSError):
                await writer.wait_closed()

    async def websocket(self, ws):
        if ws.request.path != '/devices/phone/tunnel' or not hmac.compare_digest(
                ws.request.headers.get('Authorization', ''), 'Bearer ' + self.token):
            await ws.close(1008, 'Unauthorized')
            return
        if self.phone is not None:
            await ws.close(1013, 'Phone already connected')
            return
        self.phone = ws
        log.info('Phone connected')
        try:
            await ws.send(json.dumps({'type': 'status', 'text': 'Phone tunnel connected'}))
            async for message in ws:
                if isinstance(message, bytes):
                    if len(message) < 4:
                        raise ValueError('Invalid frame')
                    if struct.unpack('!I', message[:4])[0] == self.stream and self.writer:
                        self.writer.write(message[4:])
                        await self.writer.drain()
                else:
                    if len(message) > 4096:
                        raise ValueError('Control message too large')
                    control = json.loads(message)
                    if control.get('id') != self.stream:
                        continue
                    kind = control.get('type')
                    if kind == 'ready' and self.ready and not self.ready.done():
                        self.ready.set_result(True)
                    elif kind in ('close', 'failed'):
                        if self.ready and not self.ready.done():
                            self.ready.set_exception(ConnectionError('Phone HDC unavailable'))
                        if self.writer:
                            self.writer.close()
        except Exception as error:
            log.info('Phone tunnel ended: %s', type(error).__name__)
        finally:
            self.phone = None
            if self.ready and not self.ready.done():
                self.ready.set_exception(ConnectionError('Phone disconnected'))
            if self.writer:
                self.writer.close()
            log.info('Phone disconnected')


async def main():
    tunnel = PhoneTunnel(os.environ['AGENT_TOKEN'])
    listener = await asyncio.start_server(tunnel.local_client, '127.0.0.1', 18889)
    async with listener, serve(tunnel.websocket, '127.0.0.1', 18083,
                              max_size=1024 * 1024, max_queue=16,
                              ping_interval=15, ping_timeout=15):
        log.info('Ready: loopback HDC 18889, WebSocket 18083')
        await asyncio.Future()


if __name__ == '__main__':
    logging.basicConfig(level=logging.INFO, format='%(asctime)s %(message)s')
    asyncio.run(main())
