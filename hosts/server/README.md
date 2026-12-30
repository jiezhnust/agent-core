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
This first version has one session per agent instance for one trusted owner. Requests
execute serially. Model credentials and session files live only on the server.
It provides the time tool; memory tools are not wired into this host yet.

## Instances and tools

`src/instances.rs` separates an instance's identity, reusable role, and device
binding. Session storage keys and the in-memory session lookup use instance IDs,
so two devices can use the same role without sharing a conversation.

The private model configuration may include an `instances` array:

```json
{
  "instances": [
    {"id":"assistant","role_id":"assistant","device_type":"phone","device_id":"phone"},
    {"id":"yangming","role_id":"yangming","device_type":"phone","device_id":"phone"},
    {"id":"toy-a","role_id":"assistant","device_type":"esp32","device_id":"board-a"}
  ]
}
```

Without this array, the two existing phone instances are used with unchanged
session keys. An explicit array replaces those defaults; keep the phone IDs
above if the current app is used. IDs are manually provisioned at this stage,
and roles must exist in the bundled `agents/` definitions. Invalid or duplicate
instance IDs, unknown roles, and missing device IDs are rejected at startup.

Use `POST /chat` with `{"instance":"toy-a","input":"Hello"}` and
`GET /history/toy-a`. The phone's existing `agent` request field remains accepted
as an instance selector. `/agents` lists reusable roles, not device instances.

`src/tools/mod.rs` assembles tools per run. `server.rs` provides the working
time tool; `phone.rs` and `esp32.rs` are the boundaries for device proxy handlers.
They currently expose no device actions because device registration and command
transport have not been implemented. Binding data is not device authentication;
the existing single-owner service token still authorizes requests. No account,
pairing, UUID provisioning, or instance-management HTTP API is introduced here.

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

## Direct phone tunnel (development)

```text
Cloud Hypium → cloud HDC → 127.0.0.1:18889
                              ↕ authenticated WSS /devices/phone/tunnel
                         phone app → 127.0.0.1:<debugging port> → HDC daemon
```

`phone_tunnel.py` runs separately under `agent-phone-tunnel.service`. Install
`websockets==15.0.1` in its Python environment (the current deployment reuses
the speech venv). Copy the script beside `tls_frontend.py`, install the service,
reload systemd, start the service, and restart the TLS frontend. The shared
`AGENT_TOKEN` authenticates the single-owner phone; the phone validates the TLS
certificate with `serviceCaPem`. Neither port 18083 nor 18889 is public.
The tunnel forwards one HDC TCP stream, including binary data, with bounded
queues. Cloud HDC creates UI-test RPC forwards locally, so Hypium requires no
additional public ports. Core is unchanged; the server host exposes the phone
tools described below.

In the phone's private `model.local.json`, set `phoneTunnelPort` to its current
wireless debugging port. Omit this field to disable the tunnel. Launching or
returning to the app starts the configured connection. Restart the app after
changing configuration. Wireless debugging and system HDC trust are still
required. The port may change and is currently configured manually. There is
no production device pairing yet. While the app process remains alive, dropped
WebSocket connections reconnect automatically with exponential backoff (about
1, 2, 4, 8, 16, then 30 seconds, plus small jitter). Only one retry timer is
scheduled; late callbacks from an old socket cannot tear down a new connection.
Connection attempts time out after 15 seconds, and WebSocket ping/pong detects
silent failures. An authenticated connection resets the backoff. Temporary
disconnects retain the existing background data-transfer task. Explicit stop
or ability destruction cancels retries; authentication rejection stops retries
until configuration is corrected. OS suspension/termination still limits when
phone-side timers can run.

The app renews its background data-transfer authorization when the user sends
a task, so an old idle grant is not relied on for a new phone-control run.
HarmonyOS can still revoke authorization; this is not an unlimited background
execution guarantee. A phone-worker timeout stops the run rather than inviting
repeated model retries. Runs have a 180-second cancellation budget; an in-flight
tool and return-to-app cleanup may finish afterward. Frontend and phone request
timeouts are 310 and 330 seconds respectively to allow this bounded cleanup.
Transport errors distinguish timeout, connection failure and interruption; a
lost response does not imply that an action never executed.

Context capacity and automatic compaction are driven by the model-derived
token budget: context window minus reserved output and a 10% safety margin.
The cloud host uses `ContextBudget::token_only()` with that session token
limit; there is no separate character cutoff. Compaction summarizes completed older turns, then older complete tool batches
inside a long task when needed, preserving recent batches and original history.

The app requests a background data-transfer task and records status in its
private `bridge-diagnostics.log`; this is not a guarantee against suspension,
lock-screen restrictions, network changes, or termination by the system.

On the cloud, connect HDC to `127.0.0.1:18889`, then run:

```sh
python verify_phone_hypium.py
```

If using a nondefault HDC server, pass `--server-port PORT` and ensure **all**
`hdc` CLI commands use that same server (a wrapper invoking `hdc -s PORT` works).
Hypium's CLI forwarding commands otherwise may use the default server even
when `connector_server` is supplied.

Verified on Pura 70 (`HBN-AL00`) with USB physically disconnected and workstation
`hdc list targets` empty: cloud Hypium opened Settings, clicked WLAN by text,
verified “可用 WLAN”, returned, and reopened the agent app. This also exercised
the phone relay while its app was backgrounded; it was a short functional test,
not a long-running reliability test. No Wi-Fi settings were changed.

Transport checks: `python -m unittest -v test_phone_tunnel test_tls_frontend`.

## Cloud phone tools

Instances bound to device ID `phone` receive `phone_read_layout`,
`phone_list_apps`, `phone_launch_app`, `phone_click_text`, `phone_tap`, `phone_swipe`, and
`phone_back`. Other phone IDs receive no tools until their executor is mapped;
ESP32/server instances do not receive these phone tools.

Rust tool handlers call `phone_executor.py` on **loopback 18084**. It validates
the bound device, action and arguments, then sends the action to a persistent
Hypium child process. One driver/connection is reused across sequential calls.
The parent retains a 45-second per-call timeout and kills a stuck worker; the
next request starts a new worker. Mutating actions are never automatically replayed.
After a stale RPC connection fails, read-only layout/app-list queries reconnect
and retry once within the existing per-call timeout.
No arbitrary shell endpoint is provided. Layout
results preserve visible text, control IDs, bounds and checked state, capped
at 160 nodes. Each successful action returns its **post-action layout** in
`result.layout`; the model uses that to verify the result and choose its next
action without an extra read call. An explicit read is still useful initially,
after external UI changes, or when the returned state is uncertain. If layout
capture fails after an action, the error preserves completion/uncertainty metadata
and the driver is invalidated. The host permits up to 16
model rounds for multi-step navigation.

`phone_list_apps` reads installed bundles using the system bundle manager,
without navigating the UI. Input supports package-ID substring `query`, `offset`
and `limit` (default 20, maximum 30). It returns installed/matched counts,
`next_offset`, package IDs, available labels and real launcher ability/module
entries from launcher skills. Some localized labels remain resource references;
these have `name: null` and `label_resource` rather than an invented app name.
Filtering currently matches package IDs, not unresolved Chinese labels. App
metadata is cached for five minutes; the package list is refreshed on each call.

The current deployment installs Hypium `6.1.0.210` in
`/opt/phone-control-test`, reuses the existing root-owned cloud HDC server on
18711, and runs `agent-phone-executor.service` in that environment. Its PATH
contains an `hdc` wrapper that always selects server port 18711; HDC's target
is `127.0.0.1:18889`. HDC libraries are under
`/home/phonebridge/phone-agent-test`. Provision these paths/server connection
before starting the worker on another machine. Only the first call (or recovery
after a failure) initializes a driver. Results include `connection_reused` and
`elapsed_ms` for observing cold versus warm execution.

The TLS unit Wants the agent service rather than Requires it: restarting
`agent-core` leaves TLS and existing phone tunnels running. Restart TLS only
when changing the frontend itself. Restarting TLS still breaks existing phone
WebSockets; the phone now reconnects automatically while its process can run.

Live test: the real Yangming cloud instance enabled dark mode using 13 phone
tool calls. It detected that clicking the label had not enabled the switch,
used layout coordinates to tap the switch, then verified `checked=true` and
the selected dark appearance. An independent layout read confirmed the result.
USB remained disconnected. This test changed the requested appearance setting;
it did not change the existing eye-comfort setting.

Worker validation: `python -m unittest -v test_phone_executor`.

Persistent-driver verification on Pura 70 with USB disconnected: a cold read
took 5.2 seconds; five subsequent actions reused the same driver and took
1.1–2.4 seconds each, including post-action layout capture. The test opened
Settings, entered WLAN, returned and reopened the agent app. It verified the
expected page text directly from each action's returned layout without separate
read calls and did not change network settings. These are executor timings;
model response latency is additional.

The real cloud agent also checked WLAN and returned to the assistant using four
action calls with no standalone `phone_read_layout` calls. It navigated using
the post-action layouts. No network configuration was changed.

After any task that invokes a phone tool, the **server host** now performs a
return-to-agent cleanup, on both successful and failed model runs. It launches
`com.zj67.myapplication/EntryAbility` and verifies that the focused window belongs
to that app. This internal `phone_return_to_agent` executor action is not exposed
as another model tool and does not depend on the model remembering to return.
Plain conversations that use no phone tools do not trigger it. Successful chat
responses include `returned_to_agent`; if the return or focus verification fails,
the host reports that failure rather than silently claiming completion.
The phone-facing answer also appends the verified return status, because the
model's answer was generated before this host cleanup. A live WLAN-read task
that did not ask the model to return completed with `returned_to_agent=true`;
the host reopened the app and verified its focused window after the model ended.

Reconnect fault injection with the new phone build passed both in the foreground
and with Settings in front: a service restart recovered in about 1.4 seconds;
after a four-second outage the background app reconnected about 3.7 seconds
after service startup, read the layout again and returned to the agent. No app
reopening was needed. USB was attached during these reconnect-specific tests;
the disconnected-USB reconnect variant has not yet been run. The earlier direct
tunnel/control tests above were performed with USB disconnected.
