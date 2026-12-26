<img src="assets/brand/farcaster.svg" alt="Farcaster app icon" width="128" height="128">

# Farcaster

A native, keyboard-first workspace for running and coordinating coding agents across harnesses, built around embedded Neovim and a terminal.

[Releases](https://github.com/behzade/farcaster/releases) · [Harness support](docs/harnesses.md) · [Shortcuts](docs/shortcuts.md) · [License](LICENSE)

![Farcaster showing concurrent agent sessions, a conversation, and changed files](https://github.com/user-attachments/assets/39952bde-6daa-4fb8-8181-4c061670b81f)

The agent space moves fast, and switching harnesses shouldn't mean relearning the interface or leaving Neovim behind. Farcaster puts your existing harnesses and subscriptions into one keyboard-driven workspace (with support for other terminal and external editors too).

## Supported Harnesses

Farcaster is in daily use, though it is still early and bugs or missing features are expected.

- [Codex](https://github.com/openai/codex) (`codex-cli` app server)
- [Pi](https://github.com/badlogic/pi-mono) (Pi RPC)
- [OpenCode](https://opencode.ai/) (v2+ `opencode` server)
- [Cursor](https://cursor.com/cli) (Cursor SDK)
- [Claude Code](https://github.com/anthropics/claude-code) (`claude -p`)
- Antigravity (`agy` ACP)

See the [harness feature table](docs/harnesses.md) for per-harness capabilities and caveats.

## Getting Started

Download the latest build from [Releases](https://github.com/behzade/farcaster/releases), and make sure your chosen harness (installed and signed in) and editor launcher are available in your environment.

- **macOS (ARM64):** The app is ad hoc signed and not notarized. If macOS blocks launch, allow it via System Settings → Privacy & Security → Open Anyway ([Apple guide](https://support.apple.com/102445)).
- **Linux (x86_64):** Available as a `.deb` package or AppImage. For the AppImage, mark it executable (`chmod +x /path/to/Farcaster.AppImage`) even when using `appimage-run` so desktop launchers can resolve its icon.
- **Nix (Linux x86_64 / aarch64):** With flakes enabled, install or run directly (builds from source without a binary cache):

  ```sh
  nix profile install github:behzade/farcaster
  # or run without installing:
  nix run github:behzade/farcaster
  ```

## Features

### Neovim (and other editors)

![Reviewing Rust code in Farcaster's embedded Neovim editor](https://github.com/user-attachments/assets/b24ecbe4-2984-49f9-a9df-06021d3d5cd2)

Each session has its own embedded Neovim and terminal tab powered by `libghostty` (`agent | editor | terminal`):

- Open the transcript as a temporary Markdown buffer in Neovim to navigate, select, and copy.
- Send prompts with line or visual-selection context from Neovim to the current session, another session, or a new task.

Not using Neovim? You can swap in another terminal editor inside Farcaster or open changed files in an external editor.

### Coordination Tools (MCP)

Farcaster includes an optional local MCP server (toggleable in Settings) shared across harnesses:

- **Workgraph:** Persistent tasks and dependencies (`workgraph_*`) that outlive any single session.
- **Worker Tools:** Spawn and message worker sessions across harnesses, providers, and models.

  ![A main agent coordinating workers across harnesses and models in Farcaster](https://github.com/user-attachments/assets/e38370ca-3114-470f-a396-7118a61c5e35)

- <a name="review"></a>**Review:** Agents present files, line ranges, and notes via `submit_review`. Open them in your chosen editor, with quickfix navigation in Neovim.

### Voice

Send spoken prompts (including code context from the editor) using Hex by enabling Voice in Settings → General. See [voice shortcuts](docs/shortcuts.md#voice) for controls.

- Requires Hex desktop running with its local API (Linux: Hex 3.3+; macOS: the Rust version of Hex).
- Spoken replies (when outside chat) use `say` on macOS and `espeak-ng` on Linux (included in Nix, recommended by Debian, install separately for AppImage/Arch).

### Experimental Features

<img align="right" src="https://github.com/user-attachments/assets/fce95367-519a-49da-85df-3ac2eacffed6" alt="Farcaster on Android showing a chat, file edits, test results, and the message composer" width="31%">

Use your Android phone or a second desktop to read chats, send prompts, and review diffs. Pair the devices on the same local network and keep Farcaster open on the desktop running your agents.

#### Pair an Android phone

1. Open the [latest release](https://github.com/behzade/farcaster/releases/latest) on your phone and install the file ending in `android-arm64.apk`.
2. On the desktop, open **Settings → Connections** and click **Pair device…** under **Device pairing**.
3. On your phone, tap **Open pairing → Scan QR code** and point the camera at the code on the desktop.
4. Click **Approve** on the desktop only if both devices show the same six-digit code.
5. Close Settings on your phone and tap **Open sessions** to pick a chat.

#### Pair with a URL

Click **Copy URL** beside the QR code from step 2. If the invite expires after two minutes, click **New QR**.

- On **Android**, tap **Open pairing**, paste the URL, and tap **Pair device**. Continue from step 4.
- On **another desktop**, copy the URL to the clipboard and choose **Settings → Connections → Join from clipboard**. Check the codes and approve on the first desktop.

<br clear="right">

To connect **across networks** after pairing, open **Settings → Connections → Set up relay…** on the desktop. Use the same self-hosted relay URL on both devices. Session traffic stays end-to-end encrypted.

## Development

Bug reports and focused pull requests are welcome; open an issue first for larger features. See [CONTRIBUTING.md](CONTRIBUTING.md).

Build and run from a local checkout with the included Nix dev shell:

```sh
nix develop
cargo run --locked --bin farcaster
```

## Documentation

- [Keyboard shortcuts](docs/shortcuts.md)
- [Harness feature table](docs/harnesses.md)

## Thanks

Thanks to [Zed](https://zed.dev/) for [GPUI](https://gpui.rs/), [GPUI Component](https://github.com/longbridge/gpui-component), and [T3 Code](https://github.com/pingdotgg/t3code) for the UI inspiration. Licensed under [GPL-3.0-or-later](LICENSE).
