# HarmonyOS host

ArkTS → asynchronous N-API C++ worker → Rust `agent-core` → HTTPS cloud model.
The UI sends text into one in-memory core session. The HarmonyOS model
implementation reuses `agent-openai-adapter` to build requests and parse replies.
It discovers the model capacity once and applies the core token budget.
This first chat uses complete responses; mobile streaming and tools are not wired yet.
Core remains unchanged and has no HarmonyOS dependencies.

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
There is no automatic retry, persistence, cancellation, or background execution.
