# RShell

**English** | [简体中文](README.md)

RShell is a native terminal and SSH client for Windows x64, built with Rust. It centers on **post-quantum credential encryption** and **local terminal / command-line capabilities**, and integrates multi-protocol remote connections, SFTP file transfer, an AI assistant and external MCP — suited to everyday local development and server operations.

<img width="1920" height="1080" alt="RShell main window" src="crates/rshell-app/assets/rshell-main-en.png" />

## Highlights

### Security and credential protection

- **Post-quantum master key architecture (`pqc_master.key`)**: unified **ML-KEM-1024 + AES-256-GCM** protection (`RSHELL-PQ-2` envelopes and transparent SQLite `DB_DEK` column encryption) secures saved SSH passwords, managed private keys and passphrases, JumpServer credentials, model API keys, AI chat history, and the local cross-host command history database (`command-history.db`), with seamless backward compatibility for legacy encrypted files.
- **Three selectable protection & unlock modes ("Settings → Encryption")**: all three modes enforce an outer hardware-bound layer tied to the current Windows user (DPAPI) and system disk serial; switching modes only rewraps `pqc_master.key` with zero database re-encryption:
  1. **System Default Protection (Windows DPAPI)**: unlocks seamlessly after Windows sign-in without a master password or USB key.
  2. **Master Password (Win+L screen lock / logoff / reboot protection)**: wraps the master key with `Argon2id + DPAPI`; the unlocked factor resides solely in Windows LSA volatile logon-session memory (`CRED_PERSIST_SESSION`, bound to `Logon LUID`), shared across GUI restarts, `rshell-cli`, and MCP while unlocked, and automatically clears the LSA token and locks the workspace on `Win+L` screen lock, session disconnect, Windows logoff, or reboot (keeping established background SSH connections alive).
  3. **USB Hidden Volume Key (Plug to Read · Unplug to Lock)**: stores a 256-bit random key inside a 16 MB driveless FAT hidden volume on a removable USB drive (invisible in File Explorer, UAC-free runtime access via `\\?\Volume{GUID}\`), unsealing jointly with local DPAPI; unplugging the USB drive wipes the master key from RAM (`Zeroizing`) within ~1 s and displays a lock overlay while keeping established background SSH sessions alive, automatically unlocking once plugged back in.
- **Cross-PC master key backup & recovery (`.rkm`)**: export and import `pqc_master.key` via "Settings → Encryption" using a transfer passphrase (at least 8 characters, pure `Argon2id + AES-256-GCM` without local DPAPI), re-binding to the target machine's Windows DPAPI and system disk upon import.
- **Encrypted session migration (`.rsh`)**: via "File → Import/Export → Export all RShell sessions (.rsh)…", set a master password of at least 16 characters to export all session settings and saved SSH passwords securely across devices. Private keys and passphrases, host trust, folder groups, JumpServer logins and model keys must be configured separately on the target device; `.xts` only exchanges Xshell configuration.
- **Host keys and execution boundary**: the first SSH connection records the host fingerprint automatically, and a changed key is blocked. AI-suggested commands are shown only as editable drafts and must be confirmed before execution.

### Local terminal and toolchain

- **Built-in shell out of the box (default)**: the start page, new tabs and disconnect fallback run the built-in shell without requiring Git for Windows, providing a local prompt and Bash-compatible syntax. Keep all three executables together in the install directory or portable package.
- **Switchable local shells**: in "Settings → Session → Default shell", switch to local **Git Bash** (fast startup; requires Git for Windows) or **local PowerShell**, with auto-detection and custom paths.
- **Connection retries**: While connecting, choose Cancel connection on the toolbar or in the tab context menu. Press Enter or click Reconnect to retry a failed or canceled connection in the same tab. When JumpServer (KoKo) rejects an MFA code and allows another interactive attempt, enter a fresh code in the reopened dialog. After an established remote session ends, the scrollback is kept by default; press Enter to switch the tab back to the default local shell, or click "Reconnect" to restore the remote connection.
- **Command-line CLI (`rshell-cli.exe`)**: for local scripts and automation — saved-session commands, SFTP transfer, content-based directory sync, and JumpServer login with second-factor codes and asset operations. Missing login information prompts the caller to ask the user; explicit IP/user/password connections are rejected with a suggestion to use system `ssh`. Disabled by default; enable it explicitly in "Settings → Session". See the [CLI guide](docs/CLI.md).
- **Local external MCP and audit**: in "Tools → MCP settings", external AI clients can attach to bound terminals, with connection and session authorization, command allow/deny lists, a configurable approval switch and local call records. See the [MCP guide](docs/MCP连接方案.md).
- **Local cross-host command history and troubleshooting**: independent of remote server history, locally records executed commands and output excerpts across terminals, CLI, MCP and AI. Automatically ignores edits inside full-screen editors (`vim`, `less`, `htop`), skips password prompts and masks common credentials; press `Ctrl+Shift+H` to open a standalone window for cross-host search, error-only filtering, incident timeline, on-demand row details, safe draft insertion without auto-running, and one-click AI troubleshooting.

## Other features

- **Modern top bar and free docking workspace**: combines menus, shortcut sessions and one-click view modes (Default / Quick / Focus under "View → Panel layout"). The Sessions panel, SFTP files, command history, AI chat and multiple terminals support flexible splits, tab merging, resizing, edge collapsing and floating windows, remembering the last layout.
- **Appearance & interface language**: customize 4 theme presets, 6 accent colors, global font size (11–18 px), UI density, corner radius, sidebar icon style, and Simplified Chinese / English in "Settings → Appearance", applied immediately across all panels.
- **SSH login command** — Open Edit session → SSH and enable “Run a command after connecting”. Choose 8 hours, 24 hours, 3 days or 7 days, then save the session. Set the default under Settings → Connection & Keepalive → Default SSH shell idle timeout. It starts at 24 hours (`export TMOUT=86400`) and only fills an empty command when enabled. Picking a duration replaces the editable command. Existing commands are preserved until you change them. The shell must support TMOUT and allow changes. Off by default per session. Each new interactive shell receives the command once, including reconnects. Duplicated channels use the original connection's settings. Only use this where permitted and when login opens a shell directly. The command is stored locally in plain text (1024 UTF-8 bytes maximum). Never enter secrets. CLI, SFTP, tunnel-only connections and portable `.rsh` files exclude this feature.
- **Multi-protocol remote access**: SSH, Telnet, serial and JumpServer bastion asset sync and connection. SSH supports passwords, managed/file private keys, multi-round keyboard-interactive authentication (including second-factor codes), a 60-second default keep-alive (global or per session), and local/remote port forwarding and SOCKS5 tunnels. See [SSH tunnels](docs/TUNNELS.md).
- **Connection diagnostics**: SSH and Telnet print the target, resolved addresses, connected TCP peer and port, and failure details in the terminal. An address in the 198.18.0.0/15 range may belong to a proxy and cannot confirm the server’s actual IP.
- **Sessions and terminal experience**: folder groups, session-tree drag sorting and quick search; the shortcut bar offers “Edit session” on right-click to view or change session details and a "Shortcuts" window for editing saved sessions and managing pinned items; light and dark themes, smooth scrolling and scrollback. In the terminal `Ctrl+V` is passed through to remote applications; paste with `Ctrl+Shift+V` or `Shift+Insert`. See [session tree](docs/SESSION_TREE.md) and [shortcuts](docs/SHORTCUTS.md).
- **Connection settings**: host-key and user-key managers show records in tables; JumpServer settings are field-aligned, with second-factor and sign-out actions confirmed in dedicated dialogs.
- **File transfer in a dockable panel or standalone window**: built-in SFTP and ZMODEM (`sz` / `rz`) with dual-pane filtering, drag-and-drop upload/download, recursive directory transfer, pause and verified resume, and safe deletion with path confirmation.
- **Built-in AI assistant**: Q&A, command generation and explanation, and error troubleshooting around the current terminal's limited context, with the context attachment switchable at any time.

## Download and install

Download the Windows x64 installer or portable ZIP from [GitHub Releases](https://github.com/gooddayday009/rshell/releases) (Windows 10 1809, Windows 11 and later).

- **PATH**: the installer adds the install directory to the current user's `PATH` by default (removed on uninstall); the portable package does not modify `PATH`. Adding it to `PATH` does not enable the CLI.
- **Optional components**: the AI assistant needs a model endpoint you configure; the Agent component is downloaded on demand, see [Agent component](docs/AGENT_COMPONENT.md).

## Using with AI tools

RShell provides two ways to integrate with AI coding and operations tools such as **Codex**, **Claude Code**, and **Qoder**: **command-line CLI (`rshell-cli` + Agent Skill)** and **local external MCP**.

| Integration | Best for | Security & permission boundary |
| --- | --- | --- |
| **`rshell-cli` + Agent Skill** | Headless remote commands (`exec`), SFTP transfers, SHA-256 directory sync, and JumpServer asset lookup/operations | Must be enabled explicitly in "Settings → Session"; rejects direct IP/password connections; blocks changed host keys; no GUI confirmation dialog per command |
| **Local external MCP** | Reading the viewport and submitting commands to **already-open** interactive terminal tabs in RShell | Must be enabled and bound to a tab in "Tools → MCP settings"; supports read-only/read-write permissions, allow/deny command rules, per-command approval, and audit logs |

### Option 1: Use `rshell-cli` with an Agent Skill (Codex / Claude Code / Qoder)

1. **Prerequisites**:
   - Install RShell (the installer adds `rshell-cli.exe` to the current user's `PATH` by default) and verify with `rshell-cli --version`.
   - Open RShell GUI → **Settings → Session** and enable **Enable command-line (CLI)** (disabled by default).
2. **Get and install the built-in `rshell-cli` Skill**:
   This repository ships the ready-to-use skill at [skills/rshell-cli/](skills/rshell-cli/) ([SKILL.md](skills/rshell-cli/SKILL.md), [CLI reference](skills/rshell-cli/references/cli-reference.md), and [setup guide](skills/rshell-cli/README.md)).

   - **Method A: One-click apply inside RShell GUI (easiest)**
     Open RShell GUI → **Settings → Session**, select the target AI tools under **AI Tool Skill (rshell-cli)** (Shared `~/.agents`, Codex, Claude Code, and Qoder are selected by default; Antigravity is also available), and click **Apply Skill Locally**.

   - **Method B: Install with `npx skills` (supports Codex, Claude Code, and Qoder)**

     ```powershell
     npx skills add gooddayday009/rshell
     ```

   - **Method C: Copy or link directly from this repository (no Node.js required)**

     Skill directories and triggers by AI tool:

     | AI Tool | Global Skills Directory | Project Skills Directory | Trigger |
     | --- | --- | --- | --- |
     | **Codex** | `~/.agents/skills/` or `~/.codex/skills/` | `.agents/skills/` | Auto-matched from prompt, or `$rshell-cli` |
     | **Claude Code** | `~/.claude/skills/` | `.claude/skills/` | Auto-matched from prompt, or `/rshell-cli` |
     | **Qoder** | `~/.qoder/skills/` | `.qoder/skills/` | Auto-matched from prompt, or `/rshell-cli` |

     After cloning this repository, run the following PowerShell commands from the repository root:

     ```powershell
     $src = (Resolve-Path '.\skills\rshell-cli').Path

     # Shared cross-tool directory (recognized directly by tools that scan ~/.agents/skills)
     New-Item -ItemType Directory -Force "$HOME\.agents\skills" | Out-Null
     Copy-Item -Recurse -Force $src "$HOME\.agents\skills\rshell-cli"

     # Link into individual AI tool directories as needed (directory junctions stay in sync without Administrator privileges)
     # Codex
     New-Item -ItemType Directory -Force "$HOME\.codex\skills" | Out-Null
     New-Item -ItemType Junction -Path "$HOME\.codex\skills\rshell-cli" -Target "$HOME\.agents\skills\rshell-cli"

     # Claude Code
     New-Item -ItemType Directory -Force "$HOME\.claude\skills" | Out-Null
     New-Item -ItemType Junction -Path "$HOME\.claude\skills\rshell-cli" -Target "$HOME\.agents\skills\rshell-cli"

     # Qoder
     New-Item -ItemType Directory -Force "$HOME\.qoder\skills" | Out-Null
     New-Item -ItemType Junction -Path "$HOME\.qoder\skills\rshell-cli" -Target "$HOME\.agents\skills\rshell-cli"
     ```

3. **Run in chat**:
   - Ask the AI to inspect servers or transfer files in plain language (e.g., search matching sessions via `search --json`, run read-only diagnostics first, explain impact before modifying state, and preview directory sync with `--dry-run`).
   - Never paste plaintext passwords or MFA codes into chat. Sign in to JumpServer via the RShell GUI or a masked local PowerShell stdin pipe; see the [CLI guide](docs/CLI.md).

### Option 2: Connect via local external MCP (Codex / Claude Code / Qoder)

1. In RShell GUI, open **Tools → MCP settings**, enable the local service, create a client connection, and configure session permissions and command allow/deny rules.
2. Switch to the target open terminal tab, return to **Access**, and click **Bind current tab** and **Copy MCP config** (the copied snippet contains absolute paths to `rshell.exe` and the config directory plus the connection UUID).
3. Add the configuration to your AI tool:
   - **Claude Code**: add the stdio server via CLI (replace the paths and connection UUID with the values copied from RShell):
     ```powershell
     claude mcp add --transport stdio rshell -- "C:\Path\To\rshell.exe" --mcp-server --connection "<CONNECTION-UUID>" --config-dir "C:\Path\To\Config"
     ```
   - **Codex**: add the stdio server to `~/.codex/config.toml` (or use `codex mcp add`):
     ```toml
     [mcp_servers.rshell]
     command = "C:\\Path\\To\\rshell.exe"
     args = ["--mcp-server", "--connection", "<CONNECTION-UUID>", "--config-dir", "C:\\Path\\To\\Config"]
     ```
   - **Qoder**: paste the `mcpServers` JSON snippet copied from RShell directly into Qoder's MCP configuration and reload.

See [MCP for external AI](docs/MCP连接方案.md) for the permission model, approval flow, allow/deny rules, and audit history.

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
- [RShell CLI Skill](skills/rshell-cli/README.md) — built-in Agent Skill for Codex, Claude Code, and Qoder ([SKILL.md](skills/rshell-cli/SKILL.md))
- [MCP for external AI](docs/MCP连接方案.md) — MCP access, permissions and audit history
- [JumpServer integration](docs/JumpServer集成方案.md) — asset sync and authentication
- [Agent component](docs/AGENT_COMPONENT.md) — download and usage
- [Local testing guide](docs/LOCAL_TESTING.md) — unit, loopback and GUI verification
- [Packaging and release](docs/RELEASING.md) — GitHub Actions packaging and release flow

## License

RShell's own code is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE): non-commercial use, modification and distribution are allowed; commercial use requires separate authorization. Third-party dependencies and fonts follow their own licenses.
