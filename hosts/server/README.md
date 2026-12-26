# Server host

Minimal single-owner agent service. The phone or ESP32 sends text; this host
runs `agent-core` with the shared HTTP/model adapter and server-side tools.
The cloud model remains remote. Server chat sessions are independent of the
phone's earlier local sessions.

- `GET /health`: liveness, no authentication.
- `GET /agents`: shared agent definitions (ID and name).
- `POST /chat`: `{"agent":"yangming","input":"Hello"}`.
- `GET /history/yangming`: user/assistant history for that agent.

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
