import asyncio
import json
import struct
import unittest

from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

from phone_tunnel import PhoneTunnel


class TunnelTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.tunnel = PhoneTunnel('test-token')
        self.ws_server = await serve(self.tunnel.websocket, '127.0.0.1', 0)
        self.tcp_server = await asyncio.start_server(self.tunnel.local_client, '127.0.0.1', 0)
        self.url = f'ws://127.0.0.1:{self.ws_server.sockets[0].getsockname()[1]}/devices/phone/tunnel'
        self.port = self.tcp_server.sockets[0].getsockname()[1]

    async def asyncTearDown(self):
        self.tcp_server.close()
        await self.tcp_server.wait_closed()
        self.ws_server.close()
        await self.ws_server.wait_closed()

    async def test_unauthorized_phone_is_rejected(self):
        async with connect(self.url) as ws:
            with self.assertRaises(ConnectionClosed):
                await ws.recv()
            self.assertEqual(ws.close_code, 1008)
        self.assertIsNone(self.tunnel.phone)

    async def test_binary_round_trip_and_disconnect(self):
        async with connect(self.url, additional_headers={'Authorization': 'Bearer test-token'}) as ws:
            self.assertEqual(json.loads(await ws.recv())['type'], 'status')
            reader, writer = await asyncio.open_connection('127.0.0.1', self.port)
            opening = json.loads(await ws.recv())
            stream = opening['id']
            await ws.send(json.dumps({'type': 'ready', 'id': stream}))
            data = b'\x00\xffHDC\r\n' * 10000
            writer.write(data)
            await writer.drain()
            received = bytearray()
            while len(received) < len(data):
                frame = await asyncio.wait_for(ws.recv(), 2)
                self.assertEqual(struct.unpack('!I', frame[:4])[0], stream)
                received.extend(frame[4:])
            self.assertEqual(received, data)
            await ws.send(struct.pack('!I', stream + 1) + b'stale')
            await ws.send(struct.pack('!I', stream) + b'reply')
            self.assertEqual(await asyncio.wait_for(reader.readexactly(5), 2), b'reply')
            await ws.close()
            self.assertEqual(await asyncio.wait_for(reader.read(), 2), b'')
            writer.close()
            await writer.wait_closed()


if __name__ == '__main__':
    unittest.main()
