# RShell

**English** | [简体中文](README.md)

RShell is a native terminal and SSH client for Windows x64, built with Rust. It centers on **post-quantum credential encryption** and **local terminal / command-line capabilities**, and integrates multi-protocol remote connections, SFTP file transfer, an AI assistant and external MCP — suited to everyday local development and server operations.

<img width="1398" height="806" alt="RShell main window" src="https://github.com/user-attachments/assets/d17b3745-6815-43b0-b389-041f2d7017b8" />

## Highlights

### Security and credential protection

- **Post-quantum credential encryption**: saved session passwords, managed keys and passphrases, model API keys and JumpServer credentials on Windows are stored with post-quantum encryption.
- **Device and user binding**: saved credentials are bound to the current Windows user and system disk so credential files cannot be read offline on another machine. After changing the system disk or Windows user, re-enter credentials or restore them from an encrypted backup.
- **Encrypted session migration (`.rsh`)**: via "File → Import/Export → Export all RShell sessions (.rsh)…", set a master password of at least 16 characters to export all session settings and saved SSH passwords securely across devices. Private keys and passphrases, host trust, folder groups, JumpServer logins and model keys must be configured separately on the target device; `.xts` only exchanges Xshell configuration.
- **Host keys and execution boundary**: the first SSH connection records the host fingerprint automatically, and a changed key is blocked. AI-suggested commands are shown only as editable drafts and must be confirmed before execution.

### Local terminal and toolchain

- **Built-in shell out of the box (default)**: the start page, new tabs and disconnect fallback run the built-in shell without requiring Git for Windows, providing a local prompt and Bash-compatible syntax. Keep all three executables together in the install directory or portable package.
- **Switchable local shells**: in "Settings → Session → Default shell", switch to local **Git Bash** (fast startup; requires Git for Windows) or **local PowerShell**, with auto-detection and custom paths.
- **Seamless local fallback after disconnect**: after a remote session ends, the scrollback is kept by default; press Enter to switch the tab back to the default local shell, or click "Reconnect" to restore the remote connection.
- **Command-line CLI (`rshell-cli.exe`)**: for local scripts and automation — saved-session commands, SFTP transfer, content-based directory sync, and JumpServer login with second-factor codes and asset operations. Missing login information prompts the caller to ask the user; explicit IP/user/password connections are rejected with a suggestion to use system `ssh`. Disabled by default; enable it explicitly in "Settings → Session". See the [CLI guide](docs/CLI.md).
- **Local external MCP and audit**: in "Options → MCP settings", external AI clients can attach to bound terminals, with connection and session authorization, command allow/deny lists, a configurable approval switch and local call records. See the [MCP guide](docs/MCP连接方案.md).
- **Local cross-host command history and troubleshooting**: independent of remote server history, locally records executed commands and output excerpts across terminals, CLI, MCP and AI. Automatically ignores edits inside full-screen editors (`vim`, `less`, `htop`), skips password prompts and masks common credentials; press `Ctrl+Shift+H` to open a standalone window for cross-host search, error-only filtering, incident timeline, on-demand row details, safe draft insertion without auto-running, and one-click AI troubleshooting.

## Other features

- **Modern top bar and free docking workspace**: combines menus, shortcut sessions and one-click layout presets (Three panels / Left-right / Right dock / Focus under "View → Panel layout"). Session manager, SFTP files, command history, AI chat and multiple terminals support flexible splits, tab merging, resizing, edge collapsing and floating windows, remembering the last layout.
- **Interface language**: Simplified Chinese and English, configurable in "Settings → Appearance and terminal → Interface language" and applied immediately. Text without an English translation falls back to Simplified Chinese.
- **Multi-protocol remote access**: SSH, Telnet, serial and JumpServer bastion asset sync and connection. SSH supports passwords, managed/file private keys, multi-round keyboard-interactive authentication (including second-factor codes), a 60-second default keep-alive (global or per session), and local/remote port forwarding and SOCKS5 tunnels. See [SSH tunnels](docs/TUNNELS.md).
- **Sessions and terminal experience**: folder groups, session-tree drag sorting and quick search; the shortcut bar supports right-click info and a "Manage" window; light and dark themes, smooth scrolling and scrollback. In the terminal `Ctrl+V` is passed through to remote applications; paste with `Ctrl+Shift+V` or `Shift+Insert`. See [session tree](docs/SESSION_TREE.md) and [shortcuts](docs/SHORTCUTS.md).
- **Connection settings**: host-key and user-key managers show records in tables; JumpServer settings are field-aligned, with second-factor and sign-out actions confirmed in dedicated dialogs.
- **File transfer in a dockable panel or standalone window**: built-in SFTP and ZMODEM (`sz` / `rz`) with dual-pane filtering, drag-and-drop upload/download, recursive directory transfer, pause and verified resume, and safe deletion with path confirmation.
- **Built-in AI assistant**: Q&A, command generation and explanation, and error troubleshooting around the current terminal's limited context, with the context attachment switchable at any time.

## Download and install

Download the Windows x64 installer or portable ZIP from [GitHub Releases](https://github.com/gooddayday009/rshell/releases) (Windows 10 1809, Windows 11 and later).

- **PATH**: the installer adds the install directory to the current user's `PATH` by default (removed on uninstall); the portable package does not modify `PATH`. Adding it to `PATH` does not enable the CLI.
- **Optional components**: the AI assistant needs a model endpoint you configure; the Agent component is downloaded on demand, see [Agent component](docs/AGENT_COMPONENT.md).

## Status and platform notes

- **Implementation and verification**: implemented, verified and pending items are tracked separately in [Current status](docs/STATUS.md).
- **macOS legacy builds**: the macOS GUI is no longer maintained and is not packaged or released; see the [macOS notes](docs/MACOS.md).

## Build and test locally

Requires the Rust toolchain and a Windows build environment. Common scripts are in `scripts/`:

```powershell
# Run for development
.\scripts\dev.ps1

# Run tests (before delivery)
.\scripts\test.ps1

# Build release artifacts
.\scripts\build.ps1
```

See the [local testing guide](docs/LOCAL_TESTING.md) for more tests, smoke tests and screenshot checks.

## Documentation index

- [Current status](docs/STATUS.md) — implemented, verified and pending items
- [Architecture](docs/ARCHITECTURE.md) — module layout and project structure
- [Shortcuts](docs/SHORTCUTS.md) — common shortcuts and customization
- [Session tree sorting and moving](docs/SESSION_TREE.md) — grouping, drag and sorting rules
- [SSH tunnels](docs/TUNNELS.md) — local/remote forwarding and SOCKS5
- [CLI](docs/CLI.md) — `rshell-cli.exe` usage and permission switch
- [MCP for external AI](docs/MCP连接方案.md) — MCP access, permissions and audit history
- [JumpServer integration](docs/JumpServer集成方案.md) — asset sync and authentication
- [Agent component](docs/AGENT_COMPONENT.md) — download and usage
- [Local testing guide](docs/LOCAL_TESTING.md) — unit, loopback and GUI verification
- [Packaging and release](docs/RELEASING.md) — GitHub Actions packaging and release flow

## License

RShell's own code is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE): non-commercial use, modification and distribution are allowed; commercial use requires separate authorization. Third-party dependencies and fonts follow their own licenses.
