# Server host

Minimal single-owner agent service. The phone or ESP32 sends text; this host
runs `agent-core` with the shared HTTP/model adapter and server-side tools.
The cloud model remains remote. Server chat sessions are independent of the
phone's earlier local sessions.

- `GET /health`: liveness, no authentication.
- `GET /agents`: shared agent definitions (ID and name).
- `POST /chat`: `{"agent":"yangming","input":"Hello"}`.
- `GET /history/yangming`: user/assistant history for that agent.
- `POST /asr`: 16 kHz mono signed PCM16 little-endian (`audio/pcm`),
  returning editable text from the separate CPU SenseVoice worker.
- `GET /asr/stream` (WebSocket upgrade): continuous PCM16 audio with server-side
  Silero VAD and automatic utterance completion.

All except health require `Authorization: Bearer <service token>`.
This first version has one session per agent for one trusted owner. Requests
execute serially. Model credentials and session files live only on the server.
It provides the time tool; memory tools are not wired into this host yet.

## Running

Set `AGENT_CONFIG` to a private JSON file with `url`, `apiKey`, and `model`.
Set `AGENT_TOKEN` to a random token of at least 32 characters, and `AGENT_DATA`
to a writable session directory. The Rust listener defaults to
`127.0.0.1:18080` (`AGENT_LISTEN` overrides it). Run `cargo run -p agent-server`.
Do not publish the plain HTTP listener. `tls_frontend.py` terminates HTTPS on
443 and proxies to loopback. It uses `AGENT_CERT` and `AGENT_CERT_KEY`.
Example systemd units run both processes as the dedicated `agentcore` user.

The HTTPS listener accepts plain TCP sockets and performs TLS handshakes inside
bounded workers (32 connections, five-second handshake timeout). HTTP headers
also have a fifteen-second timeout. An unfinished TLS connection must never
block the accept loop. Run `python -m unittest -v test_tls_frontend` to verify
this behavior; the regression tests create temporary certificates with OpenSSL.

Deployment layout:

- `/opt/agent-core/agent-server`: Linux binary.
- `/etc/agent-core/`: protected model config, service token and TLS certificate.
- `/var/lib/agent-core/sessions/`: persisted sessions, including compaction.
- `agent-core.service` and `agent-core-tls.service`: systemd services.

## Phone client mode

Cloud mode is the Harmony host's default. Its private `model.local.json` contains `serviceUrl`,
`serviceToken`, and `serviceCaPem`. It then sends chat to this service and loads
server history. It checks certificate trust and hostname; TLS verification is
not disabled. Set `"mode":"local"` explicitly to use the original on-phone
agent with `url`, `apiKey`, and `model`. Missing cloud configuration reports an
error instead of silently switching to local execution.
Do not commit any real configuration or tokens. Local deployment files are
ignored under `private/`.

This smallest transport returns the complete reply; it does not stream text
from the server to the phone yet. Phone cancellation stops its HTTP request,
but does not currently cancel an already-running server model call. There is
no public registration, multiple-user isolation, remote memory browser, or
ESP32 audio protocol in this first host.

## SenseVoice speech input

`agent-sensevoice.service` runs `sensevoice_service.py` on loopback port 18081
using the isolated `/opt/sensevoice-test/venv`, INT8 model, `tokens.txt`, and
Silero v5 `silero_vad.onnx` under `/opt/sensevoice-test/model`.
Dependencies are pinned in `requirements-sensevoice.txt`. The worker uses
sherpa-onnx with one CPU thread and the same service token. The TLS frontend
authenticates speech requests before forwarding audio. Audio is processed in
memory, not saved. Neither worker port is exposed publicly:

- `18081`: completed recordings (`/asr`).
- `18082`: WebSocket utterance streaming (`/asr/stream`).

In cloud mode, tap the microphone once and speak. The phone uploads PCM frames
as they arrive. Approximately one second of silence after speech triggers VAD
completion; the server sends `endpoint`, then a `final` transcript. The phone
stops recording and fills the input box without sending a chat message.
An optional second tap sends `{"type":"finish"}` to flush the utterance.
The server sends `ready` before recording begins and `error` on failure.
Text events are JSON; audio messages are binary 16 kHz mono PCM16 little-endian.

The server accepts one streaming utterance at a time. Silence without speech
times out after ten seconds of audio; recordings have a sixty-second safety
limit. The phone bounds its unsent-audio queue to three seconds and cancels
recording/connection when backgrounded or leaving the page. Certificate and
hostname verification remain enabled. Explicit local mode retains system ASR.

This is utterance-based recognition, not word-by-word model streaming:
SenseVoice runs once on the speech segment produced by VAD. The microphone
does not remain open after the transcript is returned.

Validate worker behavior with `python -m unittest -v test_sensevoice_service
test_sensevoice_stream` in the speech environment. Deployment copies both
`sensevoice_service.py` and `sensevoice_stream.py` alongside the TLS frontend.
