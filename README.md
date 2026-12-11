<p align="center">
  <img src="assets/openquota-icon.png" alt="OpenQuota logo" width="88">
</p>

<h1 align="center">OpenQuota</h1>

<p align="center">
  Track usage and limits across your AI coding tools.
</p>

<p align="center">
  <a href="https://github.com/deviffyy/OpenQuota/actions/workflows/ci.yml"><img src="https://github.com/deviffyy/OpenQuota/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="https://github.com/deviffyy/OpenQuota/releases/latest"><img src="https://img.shields.io/github/v/release/deviffyy/OpenQuota" alt="Latest release"></a>
  <a href="https://github.com/deviffyy/OpenQuota/releases"><img src="https://img.shields.io/github/downloads/deviffyy/OpenQuota/total" alt="Total downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
</p>

OpenQuota brings usage data from Claude Code, Codex, Cursor, Copilot, and other AI coding providers
into one compact panel. See session and weekly limits, reset times, token usage, and estimated
spend at a glance.

<p align="center">
  <img src="assets/openquota-demo.gif" alt="OpenQuota dashboard showing animated AI usage in light and dark themes" width="840">
</p>

## Download

| Platform | Available builds                           | Download                                                                      |
| -------- | ------------------------------------------ | ----------------------------------------------------------------------------- |
| Windows  | x64 and ARM64 installers                   | [Download for Windows](https://github.com/deviffyy/OpenQuota/releases/latest) |
| macOS    | Universal DMG for Apple Silicon and Intel  | [Download for macOS](https://github.com/deviffyy/OpenQuota/releases/latest)   |
| Linux    | x64 and ARM64 AppImage and Debian packages | [Download for Linux](https://github.com/deviffyy/OpenQuota/releases/latest)   |

Open the latest release and choose the file for your platform:

- **Windows:** `_x64-setup.exe` or `_arm64-setup.exe`
- **macOS:** `_universal.dmg` — requires macOS 11 or later
- **Linux:** `.AppImage` or `.deb`

Starting with 0.6.0, each release includes a `SHA256SUMS.txt` file for verifying downloads.
OpenQuota checks for updates automatically. Update payloads are cryptographically signed with the
project's updater key, independently from operating-system package signing.

When native signing is disabled (the current default), Windows installers are not
Authenticode-signed, while the macOS app uses an ad-hoc signature and is not Apple-notarized.
Windows SmartScreen or macOS Gatekeeper may therefore ask for confirmation. Download OpenQuota only
from this repository's official release page; on macOS, manual approval may be required in Privacy
& Security. Each release states its exact native-signing status in its notes.

## Supported providers

- **[Claude Code](docs/providers/claude.md)** — session and weekly limits, model-specific usage,
  token history, and estimated spend
- **[Codex](docs/providers/codex.md)** — session and weekly limits, credits, token history, model
  breakdown, and estimated spend
- **[Cursor](docs/providers/cursor.md)** — total, Auto and API usage, credits, token history, and
  estimated spend
- **[Antigravity](docs/providers/antigravity.md)** — Gemini, Argon and Claude/GPT quota pools, read from the CLI first
- **[Copilot](docs/providers/copilot.md)** — premium requests, extra usage, chat and completion
  quotas, plus organization billing
- **[Devin](docs/providers/devin.md)** — daily and weekly limits, reset times, and extra usage balance
- **[Grok](docs/providers/grok.md)** — weekly allowance, extra usage status, token history, and
  estimated spend
- **[OpenCode](docs/providers/opencode.md)** — OpenCode Go session, weekly and monthly spend caps,
  plus local hosted usage history
- **[OpenRouter](docs/providers/openrouter.md)** — credit balance and daily, weekly and monthly spend
  (API key)
- **[Z.ai](docs/providers/zai.md)** — GLM Coding Plan session, weekly, and web-search quotas (API key)
- **[Kimi](docs/providers/kimi.md)** — Kimi Code session and weekly quotas (API key)
- **[MiniMax](docs/providers/minimax.md)** — Token Plan session and weekly quotas (API key)
- **[Sub2API](docs/providers/sub2api.md)** — user subscription limits and spend via API key, or Codex, Claude,
  Antigravity and Grok upstream account quotas via administrator login
- **[CLIProxyAPI](docs/providers/cliproxyapi.md)** — Codex, Claude, Antigravity and Grok credential
  quotas from a CLIProxyAPI server's management API, on one card per server

Most providers use credentials already available on your computer. OpenRouter, Z.ai, Kimi, and
MiniMax require API keys, which you can add in Customize; OpenQuota stores them securely in your
operating system's credential store. Codex subscription limits require a ChatGPT login and are not
available in API-key-only sessions.

## Features

- **Tray or floating dashboard.** View quotas in a compact popup, or keep the panel open and move it
  around your desktop.
- **Pinned metrics.** Keep important values visible in the tray or macOS menu bar.
- **Used or left.** Display how much quota you have consumed or how much remains.
- **Usage history.** Review today, yesterday, and the last 30 days of token usage and estimated
  spend. Local-device history refreshes independently of online limits, even when a login has
  expired or the provider is unreachable. Each source keeps its last successful data if it fails.
- **Pacing alerts.** See whether your current usage is likely to last until the next reset.
- **Custom layouts.** Reorder providers and metrics, hide rows, and choose what stays visible.
- **Desktop integration.** Launch at login, use a global shortcut, and follow the system theme.
- **Fast refresh.** Cached values appear immediately and providers refresh automatically in the
  background.

OpenQuota runs locally and has no account, cloud backend, analytics, or usage telemetry of its own.

## Development

Requirements:

- Node.js 22 or later
- pnpm 11.11.0
- Stable Rust toolchain
- [Tauri 2 platform prerequisites](https://v2.tauri.app/start/prerequisites/)

Install dependencies and start the development app:

```sh
corepack pnpm install --frozen-lockfile
corepack pnpm tauri dev
```

Run the complete quality checks:

```sh
corepack pnpm verify
```

Build an installer for the current platform:

```sh
corepack pnpm build:installer             # Windows
corepack pnpm build:linux                 # Linux
bash scripts/build-macos.sh dmg          # macOS
```

For a macOS app bundle only, run `bash scripts/build-macos.sh` (or
`npm run build:macos`). Add `--check` to run the full quality checks first.
The script uses the installed dependencies, preserves an explicit
`APPLE_SIGNING_IDENTITY`, and otherwise selects a local Apple Development
certificate, falling back to ad-hoc signing if none is available. Set
`APPLE_SIGNING_IDENTITY=-` to explicitly use ad-hoc signing. Reusing the same
certificate and bundle identifier allows existing Keychain authorization to
survive rebuilds. The first signed build may still require “Always Allow”.
Notarization is a separate step. DMG builds fall back to packaging without
Finder layout if Automation permission is unavailable, then verify the image contents and print
its SHA-256 checksum. Artifacts are written under `src-tauri/target/release/bundle`.

For a Windows x64 app only, run `corepack pnpm build:windows` (or
`powershell -File scripts/build-windows.ps1`). Add `installer` to generate an NSIS installer,
and `-Check` to run the full repository checks first. The script uses installed dependencies
and the `stable-x86_64-pc-windows-msvc` Rust toolchain, including on Windows ARM64 hosts;
install it first with `rustup toolchain install stable-x86_64-pc-windows-msvc`.
It verifies the executable architecture and prints the installer's SHA-256 checksum.
Artifacts are written under `src-tauri/target/x86_64-pc-windows-msvc/release`.

Maintainers can review updater and optional native-signing requirements in
[docs/releasing.md](docs/releasing.md).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before contributing,
and report security problems privately as described in [SECURITY.md](SECURITY.md).

## Acknowledgements

OpenQuota was inspired by [OpenUsage](https://github.com/robinebers/openusage) and developed as a
cross-platform alternative for Windows, Linux, and macOS.

## License

[MIT](LICENSE)
