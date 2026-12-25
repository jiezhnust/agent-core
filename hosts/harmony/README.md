# HarmonyOS host

ArkTS → asynchronous N-API C++ worker → Rust `agent-core` → HTTPS cloud model.
The UI sends text into one in-memory core session per agent. Both desktop and HarmonyOS use `agent-model-http` for HTTP and SSE; it reuses
`agent-openai-adapter` to build requests and parse model events.
It discovers the model capacity once and applies the core token budget.
Text streams into the UI while it is generated. The host provides the read-only
Rust `get_current_time` tool from `bridge/src/tools.rs`, injected into core's loop.
It returns an RFC3339 timestamp, explicit timezone and Unix seconds from the phone
clock. Its text input accepts `UTC` or `+08:00`; the assistant defaults to +08:00
when the user does not specify a timezone. It cannot control other apps yet.
Core remains unchanged and has no HarmonyOS dependencies.

Assistant replies use `@lidary/markdown` for native Markdown rendering (headings,
emphasis, lists, code blocks and tables). `ReplyMarkdown.ets` parses the latest
streaming snapshot in order; user messages and failed replies remain plain text.
Code blocks bind directly to the latest parsed text so unfinished fences keep
updating. Tables use a small native `MarkdownTable` with explicit column widths;
wide tables and code blocks scroll horizontally. Long-press text to copy.
The original Markdown stored in the session is unchanged.

While a reply is running, the send button becomes Stop. A per-request native
handle signals core's `CancellationToken`; the shared HTTP integration drops
the active async request/response even if no SSE bytes are arriving. The core
API remains synchronous. Partial text stays visible with an “已停止” label, but
is not committed as a completed assistant message in session history. A fresh
request gets a new token. Tools already executing cannot yet be interrupted;
their completed result is retained before cancellation stops the next turn.
Server-side generation and billing cancellation remain provider-dependent.

## Build on this Windows workstation

Install the Rust target once:

```powershell
rustup target add aarch64-unknown-linux-ohos
```

Run `./build.ps1` from PowerShell after configuring the project and signing in
DevEco Studio. It builds the Rust static library, installs OHPM dependencies,
and builds the arm64 debug HAP using the installed DevEco SDK. Logs are in
`build-logs/`. Native CMake links the Rust archive from the workspace `target/`.
Build again with this script after changing Rust code; a DevEco-only build
does not rebuild the Rust archive.

The local `build-profile.json5` contains signing configuration and is ignored.
For a new checkout, copy `build-profile.example.json5` to `build-profile.json5`
and configure signing in DevEco Studio. No API keys are included in the HAP.

## Run the cloud model

Install `entry/build/default/outputs/default/entry-default-signed.hap` and launch
the app once. Provision the development model settings from this workstation's
OpenCode `vol` provider into the debug app's private files:

```powershell
./provision-model.ps1 -Device <device-serial>
```

The script selects `zhipu/glm-5.4`, transfers `model.local.json` using HDC's debug
sandbox access, and removes the temporary PC file. It never prints credentials.
The app reads the config when the first request initializes the session. Restart
the app after changing config. The private JSON is a development credential store,
not an encrypted production secret manager; uninstalling the app removes it.

Tap **Send**. Follow-up messages use the same session until the app process exits.
Requests run on a native worker; the UI disables Send while a request is running.
There is no automatic retry, persistence, or background execution.

## Streaming boundary

Rust's shared HTTP transport decodes SSE with `eventsource-stream`, then passes
model event data to `ResponseStream` in the protocol adapter. Core forwards text
through the synchronous callback and records the reply only after valid completion.
The C ABI copies each borrowed UTF-8 fragment into a bounded N-API thread-safe
queue (64 events). ArkTS receives those fragments on its own thread and updates
the UI. The Promise settles after the queue has drained; the final full reply
replaces the partial view rather than appending a duplicate. The status displays
the number of received chunks. Interrupted text is labelled incomplete.

## Debug tool-call diagnostics

Debug builds save `last-run-diagnostics.json` beside the private model config after a request. It records only call IDs, tool names, result success flags and answer completion for the latest user turn; prompts, model text, tool outputs and credentials are excluded. Consecutive call events before result events confirm one batch. This is test diagnostics, not session persistence.

On 2026-12-25, the signed debug HAP was installed on Pura 70 and tested through the chat UI with GLM-5.4. One response produced two `get_current_time` calls, both succeeded, and the assistant displayed UTC and +08:00 timestamps. Local evidence is in `build-logs/phone-multi-tool-diagnostics.json` and `build-logs/phone-multi-tool.png` (ignored by Git).

## Shared agents and switching

`agents/assistant/agent.json` and `agents/yangming/agent.json` contain shared names
and instructions. The Harmony Rust host bundles them with `include_str!`; core
has no dependency on definitions. Rebuild the app after editing a definition.
The header selector switches between the general assistant and 阳明先生.
Each agent owns one ongoing in-memory session and its own visible history.
Switching back resumes it; switching is disabled during a response. Draft text is
cleared when switching. Definitions are shared data, not duplicated personas.
The Yangming mentor uses no reference library yet and must not invent quotations.
No chat history survives app process termination; persistence remains future work.
The desktop host does not yet load these definitions.

Verified on Pura 70 with live GLM-5.4: the mentor received marker `YM7319`; after switching, the general assistant reported `NONE`; switching back restored the mentor history and it returned `YM7319`. The signed debug build and all 51 workspace tests passed. Screenshot: `build-logs/phone-agent-switch.png`.

The Yangming header and empty conversation view use the user-supplied portrait in `agents/yangming/avatar.jpg`. `build.ps1` copies it into generated app media; circular clipping is applied by ArkUI without editing the source image.
