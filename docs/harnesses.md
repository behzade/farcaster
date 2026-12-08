# Harness Feature Table

This table shows the support declared by Farcaster's adapters. Actual support can depend on the installed harness version and selected model.

All six adapters support session resume, images, stopping runs, queued follow-ups, model selection, reasoning effort selection, MCP servers, approvals, and tool activity.

| Harness | History | Fork | Steer | Compact | Modes | Usage |
| --- | --- | --- | --- | --- | --- | --- |
| Pi | Yes | Yes | Yes | Yes | No | Yes |
| Codex | Yes | Yes | Yes | Yes | Yes | Yes |
| Cursor | Yes | No | No | No | Yes | No |
| OpenCode | Yes | Yes | Yes | Yes | Yes | Yes |
| Antigravity | Yes | No | No | No | Yes | No |
| Claude | Yes | No | Yes | No | Yes | Yes |

Other differences:

- Moving sessions between projects: Pi, Codex, and OpenCode.
- Harness commands: all six.
- Native subagent activity: all except Pi and Antigravity.
- File-change events from the harness: all except Pi.

Usage notes:

- Cursor requires Node.js 22.13+ and the Cursor SDK; sign in through Settings → Connections.
- Pi's sandbox controls require an adapter for the Pi extension. Currently only one exists for `pi-nono`.
- Claude uses `claude -p`. Anthropic's guidance has been mixed on whether this usage counts toward subscription limits or separate limits.
- Antigravity's terms of service are unclear about using its harness in third-party apps. Use it at your own risk.

Sources: [Pi](../crates/agents/src/adapter/pi/mod.rs), [Codex](../crates/agents/src/adapter/codex/mod.rs), [Cursor](../crates/agents/src/adapter/cursor/mod.rs), [OpenCode](../crates/agents/src/adapter/opencode/mod.rs), [Antigravity](../crates/agents/src/adapter/antigravity/mod.rs) ([shared ACP capabilities](../crates/agents/src/adapter/acp/backend.rs)), [Claude](../crates/agents/src/adapter/claude/mod.rs).
