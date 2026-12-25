# Shared agent definitions

Each directory contains one `agent.json` with `name` and `instructions` strings.
The directory name is the stable agent ID. Definitions describe behavior; they
contain no credentials, runtime sessions or platform-specific code.

- `assistant`: general assistant.
- `yangming`: a modern mentor informed by Wang Yangming, not an impersonation.

The Harmony host bundles these files and exposes the available names to its UI.
One agent has one conversation per running app process. Switching selects the
existing conversation, not a new agent or session. Reference texts, tool
permissions and persistence are outside this first definition format.
