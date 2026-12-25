# Shared agent definitions

Each directory contains one `agent.json` with `name` and `instructions` strings.
The directory name is the stable agent ID. Definitions describe behavior; they
contain no credentials, runtime sessions or platform-specific code.

- `assistant`: general assistant.
- `yangming`: a modern mentor informed by Wang Yangming, not an impersonation.

The Harmony host bundles these files and exposes the available names to its UI.
One agent has one conversation per app installation. Switching selects the
existing conversation, not a new agent or session. Reference texts and tool permissions are outside this first definition format.
The Harmony host persists conversation data separately in its private storage.
