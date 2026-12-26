# HarmonyOS host

ArkTS → asynchronous N-API C++ worker → Rust `agent-core` → HTTPS cloud model.
The UI sends text into one core session per agent, restored from private JSON storage. Both desktop and HarmonyOS use `agent-model-http` for HTTP and SSE; it reuses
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
There is no automatic retry or background execution.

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
Each agent owns one ongoing session and its own visible history.
Switching back resumes it; switching is disabled during a response. Draft text is
cleared when switching. Definitions are shared data, not duplicated personas.
The Yangming mentor uses no reference library yet and must not invent quotations.
Completed checkpoints survive app process termination; both model context and visible user/assistant history are restored.
The desktop host does not yet load these definitions.

Verified on Pura 70 with live GLM-5.4: the mentor received marker `YM7319`; after switching, the general assistant reported `NONE`; switching back restored the mentor history and it returned `YM7319`. The signed debug build and all 51 workspace tests passed. Screenshot: `build-logs/phone-agent-switch.png`.

The Yangming header and empty conversation view use the user-supplied portrait in `agents/yangming/avatar.jpg`. `build.ps1` copies it into generated app media; circular clipping is applied by ArkUI without editing the source image.

## Phone session storage

`bridge/src/session_store.rs` implements core's `SessionStore`. Each agent uses
`filesDir/sessions/<agent-id>.json`, separate from shared definitions and model
credentials. The versioned JSON preserves all message variants, including tool
call IDs and success/error results. Files are private app data, not encrypted by
this implementation. A temporary file is flushed and replaces the previous file
by rename; interrupted temporary files are ignored on load.

The Rust host injects this store into `SessionManager`, restores using the agent
ID, resets usage and applies the current model budget. Missing files create new
sessions; invalid files report errors instead of silently starting over. ArkTS
loads user/assistant messages through `loadHistory` when opening each agent.
The original system prompt is retained with its historical session.

Checkpoints are after the user message and when a run returns, including failure
or cancellation. They are not yet taken between individual tool calls. A crash
mid-run may lose that run's progress; unfinished streamed text is not restored as
a complete assistant reply. This does not promise exactly-once tool execution.

Persistence verified on Pura 70 with live GLM-5.4: saved `GENERAL4826` for the general assistant and `MENTOR9371` for the mentor, force-stopped and relaunched the app, confirmed both visible histories restored, and each agent recalled only its own marker. Downloaded JSON records contained no marker from the other agent. All 62 workspace tests passed; signed debug build/install succeeded.

## Local voice input

Tap the microphone, grant microphone permission, speak Mandarin, then tap again
to finish (the short-speech engine can also finish automatically). Recognition
uses Harmony Core Speech Kit, `zh-CN`, offline `online: 1`, with system microphone
capture `recognitionMode: 0`. The result is appended to the existing draft and
remains editable; it is never sent automatically. Tap Send separately to send
text to the cloud model. No audio file is stored or uploaded by this app.

`ets/voice/VoiceInput.ets` owns engine lifecycle, stale callback protection and
timeouts. Recording stops on backgrounding, page disappearance, or agent switch.
Typed editing and sending are disabled until dictation finishes. Denied microphone
permission, missing local resources, engine errors and timeouts are surfaced in
the composer. No changes to Rust core are required.

Official API: https://developer.huawei.com/consumer/en/doc/harmonyos-references/hms-ai-speechrecognizer/

Verified on Pura 70: microphone permission prompt appeared; the user confirmed that “你好。” was transcribed via the new microphone button, then sent and answered by the model. A second listening session showed “正在聆听…”; pressing Home and returning cleared recording state. Signed debug build and installation passed. This was not an airplane-mode test.

## Yangming conversation theme

The Yangming agent uses a warm paper background, dark ink text, ink-colored send
control and more spacious dialogue. Neither agent shows an idle model label;
the header still shows active reply/stop status. A separate backdrop extends
through the system safe areas while controls remain above the gesture area.
Markdown, tables and code backgrounds follow the same palette. Switching to the
general assistant restores the original neutral theme. This is host presentation
only; prompts, stored histories, voice input and Rust core are unchanged.

Verified on Pura 70: a live mentor reply streamed and rendered on the warm theme; switching to the general assistant restored its neutral composer, then switching back restored the mentor theme. The follow-up signed debug build/install passed; `build-logs/yangming-bottom.png` confirms the warm backdrop reaches the bottom gesture area with the composer above it.


## Agent sidebar

Swipe right from the left 24 vp edge, or tap the header avatar/name, to open the
sidebar. Agents show portraits and a check for the current selection. Selecting
an agent resumes its own conversation; switching remains disabled during a reply.
Swipe left, tap outside, use the close button, or press Back to dismiss. Opening
cancels dictation and dismisses the keyboard without sending the draft. The
sidebar currently contains agent switching, leaving space for future actions.

Verified on Pura 70: edge swipe opens, header tap opens, left swipe/outside tap/Back dismiss, and both agents retain their histories. Signed debug build/install passed (exit 0); final layout screenshot: build-logs/sidebar-final.png. Build logs: build-logs/hap.log.

Yangming is selected on startup (looked up by agent ID). Header portraits bind
directly to observed selection state so switching updates both name and avatar.
Verified on Pura 70 after signed build/install: cold launch selects Yangming; switching to the general assistant and back updates the header portrait correctly. Screenshot: build-logs/yangming-avatar-fixed.png.

The mentor composer uses light paper (#FCFAF6), a subtle warm-gray outline,
and an ink microphone/send control instead of the previous beige palette.
Verified on Pura 70 after signed build/install: empty and focused typed composer states; test draft cleared without sending. Screenshots: build-logs/composer-paper.png and build-logs/composer-paper-active.png.


## Phone memory tool

The Rust phone host implements `create_memory` and `update_memory`, backed by a
separate private `files/memories/{agent}.json` version-1 file. Tool input remains
a JSON string in the protocol's `input` parameter. Create accepts only `content`;
the host generates a unique ID and returns it. Update requires `id` and `content`
and rejects IDs absent from this agent instead of creating a new record.
Existing IDs such as `user_name` remain supported. Fixed memory references
include both IDs and content, sorted by ID, so the model can copy exact targets.
Scope comes
from the selected agent, never from model arguments. Writes flush and atomically
replace the file; parse/I/O failures are returned as tool errors. Maximum 64
memories per agent, 2000 characters per fact, IDs restricted to 64 ASCII
letters/digits/underscores/hyphens. No credentials are stored here.

Each user turn loads a memory snapshot through `MemoryManager`, then calls the
streaming, cancellable core entry point. The snapshot is included in budget
checks and model input, not saved conversation messages. A newly saved memory
is picked up on the next user turn; the current run receives its tool result.
The tool description instructs the model to save explicit durable preferences,
avoid turning temporary emotions into traits, and acknowledge only successful
writes. Session history and memory files remain separate. A read-only memory browser is available from each sidebar agent’s details button.
No forget tool, automatic extraction or cross-agent sharing is included yet.

Verified on Pura 70: the live model requested remember, diagnostics recorded a successful tool result, and the private memory JSON contained the fictional test marker. After force-stop/relaunch the model recalled it. Fresh-session memory-only loading is covered by the host automated test; the live recall alone also had conversation history available. The temporary test record was removed afterward. Workspace tests passed; signed debug build/install succeeded (exit 0).


## Agent details and memory viewer

The sidebar separates switching (avatar/name area) from details (44 vp info
button). Info opens `AgentDetails` without changing the selected chat agent;
its memory row opens the separate `AgentMemory` route. Both have normal Back
navigation. The memory page calls `loadMemories` through N-API into Rust
`MemoryManager::list`, without model requests or writes. It reloads on page show,
shows an empty state for no records, and an error/retry state for storage errors.
Agent name, portrait and memory scope come from the row whose info button was
tapped. Chat UI, draft and per-agent conversation remain intact.

Verified on Pura 70 after signed build/install: sidebar info opens agent details; the separate Yangming memory page displays the saved name; the general assistant shows the empty state without leaking Yangming memories. Back navigation returns to the original Yangming chat after inspecting either agent. Screenshot: build-logs/memory-page.png.

Verified on Pura 70 after signed build/install: create_memory returned a generated ID, then update_memory replaced the fictional test fact under the same ID without growing the record count. Existing user_name was unchanged; test record removed. Workspace tests passed, including ID rendering, unknown-ID rejection and cross-agent update rejection.

## Memory history

The phone host exposes `memory_history` alongside `create_memory` and
`update_memory`. Input is a JSON string such as `{"id":"user_name"}`.
Scope is fixed by the host. Normal requests include current memory only;
the model queries earlier values when asked about previous facts.

Format version 2 stores `created_at_ms` and `updated_at_ms` on current records,
and an ordered history of `memory_id`, `before`, `after`, `recorded_at_ms`.
Timestamps are host-generated UTC Unix milliseconds: recording time, not
necessarily when a real-world fact became true. Creation has no before value;
deletion has no after value. Identical updates are no-ops. Deletion removes the
current record but retains history; this is not a privacy erase operation.
Current records and history use one atomic file replacement.

The core defines `MemoryChange` and the store history contract. Files, clocks,
JSON and model-facing tools remain in the host. Version-1 files are rejected
without alteration; no compatibility or automatic migration is provided.
Back up and explicitly migrate or reset old files before using this build.
Facts overwritten before this feature cannot be recovered retroactively.

Tests cover restart persistence, create/update/delete history, timestamps,
unchanged writes, malformed history and agent isolation.

Tapping a current memory card opens `MemoryHistory`, a separate read-only page.
It loads scoped history through N-API and displays changes newest first, with
local recording timestamps and old/new values. No model request is required.

Core `MemoryManager::create` reuses the existing ID for exactly identical content within the
same scope, without writing a record or history entry. Whitespace and case are
not normalized; semantic deduplication is not implemented.

The Harmony create tool delegates duplicate detection to core. Hosts supply IDs
and serialize writes per scope; create rejects ID collisions rather than replacing
an unrelated record.

The update tool delegates to core `MemoryManager::update`: unknown IDs fail
without insertion, and unchanged content skips storage and history writes.
