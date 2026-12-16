# Harness Feature Table

All six harnesses let you browse and resume saved sessions, send images, steer or stop a run, and queue follow-ups. They also support model and reasoning effort selection, MCP servers, tool activity, and token usage.

The table shows where Farcaster's adapters differ. Your harness version and model can affect which features you see.

| Harness | Fork | Move | Compact | Commands | Approve in chat | Subagents | Sandbox |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Pi | Yes | Yes | Yes | Yes | Yes | No | On, Off (requires `pi-nono`) |
| Codex | Yes | Yes | Yes | Yes | Yes | Yes | On, Auto, Off |
| Cursor | No | No | No | No | No | No | On, Auto, Off |
| OpenCode | Yes | Yes | Yes | Yes | Yes | Yes | On, Off |
| Antigravity | Yes | Yes | Yes | Yes | Yes | No | On, Off |
| Claude Code | No | No | No | Yes | Yes | Yes | On, Off, Auto on supported models |

- **Move** transfers a session and its workers to another project. Each worker's harness must support the move.
- The **Commands** column refers to slash commands from the harness.
- **Approve in chat** means you can allow or deny a tool call in Farcaster when the harness asks for permission.
- **Subagents** means Farcaster shows activity from the harness's own subagents. You can use Farcaster workers with all six harnesses.
- **Sandbox** lists the choices in the composer. Pi shows this control only when it detects `pi-nono`.

## Usage notes

- Cursor requires Node.js 22.13+ and the Cursor SDK. Run [`scripts/install-cursor-sdk.sh`](../scripts/install-cursor-sdk.sh), then sign in under **Settings → Accounts**.
- Cursor's CLI can ask for approval. Farcaster uses the [local Cursor SDK](https://cursor.com/docs/api/sdk/typescript#auto-review). **Auto** enables automatic review when available. The SDK blocks calls that need human approval.
- All harnesses except Pi report file changes to Farcaster.
- Antigravity uses the `agy` CLI to move or delete sessions. Older versions may lack session forking.
- Claude uses `claude -p`. Anthropic's guidance has been mixed on whether this usage counts toward subscription limits or separate limits.
- Antigravity's terms of service are unclear about using its harness in third-party apps. Use it at your own risk.

Sources: [Pi](../crates/agents/src/adapter/pi/mod.rs), [Codex](../crates/agents/src/adapter/codex/mod.rs), [Cursor](../crates/agents/src/adapter/cursor/mod.rs), [OpenCode](../crates/agents/src/adapter/opencode/mod.rs), [Antigravity](../crates/agents/src/adapter/antigravity/mod.rs) ([shared ACP capabilities](../crates/agents/src/adapter/acp/backend.rs)), [Claude](../crates/agents/src/adapter/claude/mod.rs).
