<div align="center">
  <img src="crates/rshell-app/assets/rshell-icon.png" alt="RShell 图标" width="128" />

# RShell

**面向 Windows 的原生终端与 SSH 客户端，集成安全凭据管理、文件传输与 AI 助手。**

使用 Rust 构建，支持本地 Shell 与远程会话。

[![Release Windows](https://github.com/gooddayday009/rshell/actions/workflows/release.yml/badge.svg)](https://github.com/gooddayday009/rshell/actions/workflows/release.yml)
[![Release](https://img.shields.io/github/v/release/gooddayday009/rshell?label=release)](https://github.com/gooddayday009/rshell/releases)
![Platform](https://img.shields.io/badge/platform-Windows%20x64-blue)
![Rust](https://img.shields.io/badge/built%20with-Rust-orange)
![Languages](https://img.shields.io/badge/i18n-EN%20%7C%20简体中文-purple)

[English](README.en.md) | **简体中文**

</div>
<img width="1920" height="1080" alt="RShell 主界面" src="crates/rshell-app/assets/rshell-main-zh.png" />

## 目录

- [项目简介](#项目简介)
- [核心功能](#核心功能)
- [下载与安装](#下载与安装)
- [AI 工具使用指南](#ai-工具使用指南)
- [项目状态与平台说明](#项目状态与平台说明)
- [本地构建与测试](#本地构建与测试)
- [文档索引](#文档索引)
- [支持项目](#支持项目)
- [许可证](#许可证)

## 项目简介

RShell 将本地 Shell、远程连接、文件传输和 AI 辅助操作集中在一个原生工作区。通过「会话」面板组织连接，并使用可停靠面板调整布局。具体实现及验收范围见[项目状态](docs/STATUS.md)。

## 核心功能

**点击弹窗外部关闭**。设置（含 MCP）、新建或编辑会话、文件夹、AI 配置和 JumpServer 配置没有未保存的修改时，可在窗口外单击鼠标左键关闭。若同时打开多个窗口，一次只关闭最上层。输入过会话密码后，请用窗口内的按钮确认或取消。密钥管理器、终端上下文预览、普通提示和未选择路径的 Xshell 导入窗口也支持外点关闭。认证、删除和命令审批沿用原有确认流程。

### 安全与凭据保护

- **高强度后量子主密钥体系（`pqc_master.key`）**：底层统一采用 **ML-KEM-1024 + AES-256-GCM**（`RSHELL-PQ-2` 信封与 SQLite `DB_DEK` 透明列加密），保护 Windows 上保存的 SSH 会话密码、托管私钥及口令、JumpServer 登录凭据、模型 API Key、AI 对话历史及本地跨主机命令历史数据库（`command-history.db`），并兼容旧版加密数据无缝迁移。
- **三种可选保护与解锁方式（「设置 → 数据加密」）**：三种模式外层均强制绑定当前 Windows 用户凭据（DPAPI）与系统盘硬件标识，防止文件被拷走离线爆破；切换模式仅重新封装 `pqc_master.key`，无需重加密业务数据库：
  1. **系统默认保护（Windows DPAPI）**：登录当前 Windows 账户后无感自动解封，无需输入主密码或插入 U 盘。
  2. **主密码加密（锁屏 / 注销 / 重启后需验证主密码）**：采用 `Argon2id + DPAPI` 双层封装；解锁后的会话因子仅驻留 Windows 内核易失内存（`CRED_PERSIST_SESSION`，绑定当前登录 `Logon LUID`），同一解锁桌面期内重启应用、`rshell-cli` 与本地 MCP 可共享免输；按下 `Win+L` 锁屏、会话断开、系统注销或重启时自动清除易失令牌并擦除内存主密钥锁定工作区（保持后台已连接 SSH 不断线）。
  3. **U 盘隐藏分区加密（插入可读 · 拔出即锁）**：将 256-bit 随机密钥写入可移动 U 盘尾部 16 MB 无盘符 FAT 隐藏卷（「此电脑」不可见，日常读取走 `\\?\Volume{GUID}\` 免 UAC 弹窗），与本机 DPAPI 联合解封；运行中拔出 U 盘在 1 秒内立即擦除内存主密钥（`Zeroizing`）并弹出锁定遮罩（后台已建立的 SSH 连接保持不断线），重新插回匹配 U 盘后自动恢复。
- **跨设备主密钥备份与恢复（`.rkm`）**：在「设置 → 数据加密」支持 `导出密钥到其他电脑...` 与 `从备份导入密钥...`，以独立传输口令（至少 8 位，纯 `Argon2id + AES-256-GCM`，不含本机 DPAPI）安全迁移或备份主密钥，导入目标电脑后自动重绑目标机硬件与系统账户。
- **会话编辑**：单击端口框可直接输入端口。右下角的红色「取消」位于「保存会话」左侧，可放弃本次编辑。
- **密码位数**：登录密码、私钥口令、主密码、确认密码、验证码和 API Key 输入框下方均实时显示当前字符数。留空沿用已保存凭据时显示 0 位。
- **加密会话迁移（`.rsh`）**：通过「文件 → 导入/导出 → 导出全部 RShell 会话 (.rsh)…」设置至少 8 位主密码，可加密导出全部会话、目录层级（含空目录）和已保存的 SSH 登录密码。导入时复用相同路径的目录，会话按原目录新增。私钥及口令、主机信任、JumpServer 登录和模型密钥需在目标设备单独配置（`.xts` 仅用于交换 Xshell 配置）。
- **主机密钥与执行边界**：SSH 首次连接自动记录主机密钥，密钥变更时强制阻断；AI 建议命令仅作为可编辑草稿展示，执行前须逐次人工确认。

### 本地终端与本地工具链

- **开箱即用的内置 Shell（默认）**：启动页、新建标签和断线回退默认使用内置 Shell，无需额外安装 Git for Windows，提供本机目录提示符与 Bash 兼容语法；安装目录或便携包需同时保留全部三个程序文件。
- **多本地 Shell 切换**：可在「设置 → 会话 → 默认 Shell」切换为本机 **Git Bash**（快速启动，需本机已安装 Git for Windows）或 **本地 PowerShell**，支持自动检测与自定义路径。
- **连接重试**：连接中可通过工具栏或标签右键菜单的「取消连接」停止等待。远端连接失败或连接建立前取消时，按回车或点击「重新连接」可在原标签重试。成功登录后再断开时，原终端滚动历史默认保留；按回车即可在原标签切回默认本地 Shell，点击工具栏“重新连接”可恢复原远端连接。
- **本地命令行 CLI（`rshell-cli.exe`）**：面向本机脚本与自动化流程，支持保存会话的远程命令、SFTP 传输、按内容同步目录及 JumpServer 登录、二次验证码和目标操作；缺少登录信息时提示用户提供，普通 IP/账号/密码显式直连会拒绝并建议使用系统 `ssh`。默认关闭，需在「设置 → 会话」显式开启，详见 [CLI 使用说明](docs/CLI.md)。
- **本地外部 MCP 与审计**：在「工具 → MCP 设置」中支持外部 AI 客户端接入已绑定的终端，提供连接和会话授权、命令白名单和黑名单、可配置审批开关及本地调用记录。详见 [MCP 配置说明](docs/MCP连接方案.md)。
- **本地跨主机命令历史与故障排查**：独立于远端服务器历史记录，在本机统一记录终端、CLI、MCP 与 AI 执行过的命令及报错输出摘要。自动忽略 `vim`、`less`、`htop` 等全屏编辑器的内部编辑操作，自动跳过密码输入并遮盖常见敏感凭据；支持 `Ctrl+Shift+H` 弹出独立窗口搜索、仅看报错、跨主机时间轴复盘、点击列表查看详情（列表显示具体 UTC 日期与时分秒，报错输出仅在详情展示，输出快照脱敏后仅保存最后 1000 个字符；长命令支持列表悬停预览及详情换行、选择复制）、复制到终端（不自动执行）及一键发往 AI 排查。

### 远程连接与工作区

- **SSH 登录命令**：右键会话 → 编辑会话 → SSH，勾选「连接成功后自动执行命令」，选择 Shell 空闲超时（8 小时、24 小时、3 天或 7 天），再点「保存会话」。在「设置 → 连接与保活 → SSH Shell 默认空闲超时」可选默认时长，初始为 24 小时（`export TMOUT=86400`）。仅在勾选时命令为空才填入默认值。选择时长会替换下方命令，也可手动编辑。已有命令不会自动改写。仅支持 TMOUT 且允许修改的 Shell 会按此设置超时。默认关闭，每个会话独立配置，关闭后保留文本。下次连接、重连或在该连接上复制 SSH 通道时，每个新交互 Shell 收到一次命令和回车。已打开的连接复制通道时沿用连接时的设置。仅在服务器策略允许且登录后直接进入 Shell 时使用，菜单或二次提示可能接收命令。命令限单行 1024 UTF-8 字节，明文保存在本机，不要填写凭据。仅隧道、CLI 和 SFTP 不发送，`.rsh` 不携带此设置。
- **SSH 交互式认证**  在 JumpServer（KoKo）身份验证器（OTP）输入框中，键入或粘贴 6 位数字即可自动验证，重试时也适用。验证码被拒后，若服务器仍允许交互式认证，会重新显示认证页，请输入新验证码。
- **多协议远程连接**：支持 SSH、Telnet、串口及 JumpServer 堡垒机资产同步与连接。SSH 支持密码、托管/文件私钥、多轮键盘交互认证（含二次验证码）、60 秒默认保活（全局或单会话配置），以及本地/远程端口转发与 SOCKS5 隧道，详见 [SSH 隧道说明](docs/TUNNELS.md)。
- **现代化顶栏与自由停靠分屏**：集成常用菜单、快捷会话栏与「默认 / 快捷 / 专注」组件查看模式，并在「设置 → 界面外观」提供主题预设、强调色、全局字号、信息密度、圆角与侧栏图标风格定制。「会话」面板、SFTP 文件、本地命令历史、AI 对话与多终端均支持自由分屏、标签合并、拖拽缩放、边缘折叠与独立浮窗，并自动记住上次布局。
- **连接诊断**：SSH 和 Telnet 连接时，终端显示目标主机与端口、域名解析结果、TCP 实际连接的 IP 和端口。连接失败时可在终端查看失败阶段和错误详情。若出现疑似代理虚拟 IP，请检查代理的 DNS 过滤设置，虚拟地址无法证明后端服务器的真实 IP。
- **会话管理与终端体验**：支持文件夹分组、会话树拖拽排序和快速搜索。右键快捷项选择「编辑会话」可查看或修改会话信息，点击「快捷管理」可添加、移除、调整顺序或编辑已保存的会话。支持深浅主题、平滑滚动与历史回看。终端内 `Ctrl+V` 透传给远端应用，粘贴使用 `Ctrl+Shift+V` 或 `Shift+Insert`。详见 [会话树说明](docs/SESSION_TREE.md) 与 [快捷键列表](docs/SHORTCUTS.md)。
- **连接配置**：主机密钥和用户密钥管理器以表格显示记录，选中后可查看详情或执行对应操作。JumpServer 设置按字段对齐，二次验证码和退出清除操作在独立弹窗中确认。
- **独立窗口文件传输**：内置 SFTP 与 ZMODEM（`sz` / `rz`）。SFTP 使用独立原生窗口，可拖至副屏且不阻塞主窗口，支持双栏过滤、拖拽上传/下载、目录递归传输、暂停与校验续传，以及带路径确认的安全删除。
- **内置 AI 助手**：围绕当前终端有限上下文提供问答、命令生成与解释、报错排查，支持随时开关上下文附带。

## 下载与安装

从 [GitHub Releases](https://github.com/gooddayday009/rshell/releases) 下载 Windows x64 版本（支持 Windows 10 1809、Windows 11 及更新版本）。

| 发行形式 | 说明 |
| --- | --- |
| 安装包 | 提供安装和卸载流程，可选择将安装目录加入当前用户 PATH。 |
| 便携 ZIP | 解压后使用，不修改 PATH；请保留包内三个可执行文件。 |

- **PATH 配置**：安装器默认勾选将安装目录加入当前用户 `PATH`（卸载时同步移除），便携包不修改 `PATH`。加入 `PATH` 不会自动启用 CLI。
- **按需组件**：AI 助手需自行配置模型接口；Agent 组件按需下载，详见 [Agent 组件说明](docs/AGENT_COMPONENT.md)。

## AI 工具使用指南

RShell 提供 **本地命令行 CLI（`rshell-cli` + Skill）** 与 **本地外部 MCP** 两种接入方式，可在 **Codex**、**Claude Code**、**Qoder** 等主流 AI 编程工具中按需搭配使用：

| 接入方式 | 适用场景 | 安全与权限边界 |
| --- | --- | --- |
| **`rshell-cli` + Agent Skill** | 无界面远程命令排查（`exec`）、SFTP 文件传输、按 SHA-256 同步目录、JumpServer 资产查询与操作 | 需在 RShell「设置 → 会话」显式启用 CLI；拒绝普通 IP/密码直连；主机密钥变更阻断；命令不弹 GUI 确认 |
| **本地外部 MCP** | 复用 RShell 中**已打开**的交互终端标签读取视口、提交命令 | 需在「工具 → MCP 设置」启用并绑定标签；支持只读/读写授权、命令白名单/黑名单、逐条人工审批与审计记录 |

### 方式一：通过 `rshell-cli` + Skill 接入（Codex / Claude Code / Qoder）

1. **前置准备**：
   - 安装 RShell（安装包默认将 `rshell-cli.exe` 加入当前用户 `PATH`），在终端运行 `rshell-cli --version` 验证可用。
   - 在 RShell GUI 打开 **设置 → 会话**，勾选 **启用命令行（CLI）**（默认关闭）。
2. **获取并安装内置的 `rshell-cli` Skill**：
   仓库已内置完整的 `rshell-cli` Skill：[skills/rshell-cli/](skills/rshell-cli/)（含 [SKILL.md](skills/rshell-cli/SKILL.md)、[参数与排错参考](skills/rshell-cli/references/cli-reference.md) 与 [详细安装说明](skills/rshell-cli/README.md)）。

   - **方式 A：在 RShell 界面一键应用到本机（最简便）**
     打开 RShell GUI → **设置 → 会话**，在「AI 工具 Skill（rshell-cli）」区域勾选目标工具（默认勾选通用 `~/.agents`、Codex、Claude Code、Qoder，也可勾选 Antigravity），点击 **一键应用 Skill 到本机** 即可自动写入对应目录。

   - **方式 B：通过 `npx skills` 一键安装（支持 Codex / Claude Code / Qoder）**

     ```powershell
     npx skills add gooddayday009/rshell
     ```

   - **方式 C：从本仓库直接复制或创建目录联接（无需 Node.js）**

     各工具对应的全局与项目级 Skill 目录及触发方式：

     | AI 工具 | 全局 Skill 目录 | 项目级 Skill 目录 | 触发方式 |
     | --- | --- | --- | --- |
     | **Codex** | `~/.agents/skills/` 或 `~/.codex/skills/` | `.agents/skills/` | 自然语言自动触发，或输入 `$rshell-cli` |
     | **Claude Code** | `~/.claude/skills/` | `.claude/skills/` | 自然语言自动触发，或输入 `/rshell-cli` |
     | **Qoder** | `~/.qoder/skills/` | `.qoder/skills/` | 自然语言自动触发，或输入 `/rshell-cli` |

     克隆本仓库后，在仓库根目录运行以下 PowerShell 命令即可安装到全局目录：

     ```powershell
     $src = (Resolve-Path '.\skills\rshell-cli').Path

     # 跨工具通用目录（Codex 等支持 ~/.agents/skills 的工具可直接识别）
     New-Item -ItemType Directory -Force "$HOME\.agents\skills" | Out-Null
     Copy-Item -Recurse -Force $src "$HOME\.agents\skills\rshell-cli"

     # 按需挂载到各 AI 工具目录（目录联接自动与上方同步，无需管理员权限）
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

3. **在对话中使用**：
   - 直接描述运维需求（如“用 rshell-cli 搜索包含 prod 的会话，检查服务状态并下载日志”），AI 工具会按 Skill 规范先 `search --json` 定位目标、只读排查优先、变更前先说明影响，目录同步先执行 `--dry-run` 预览。
   - 切勿在对话中发送明文密码或二次验证码；JumpServer 登录请使用 RShell GUI 或本机 PowerShell 掩码管道输入，详见 [CLI 使用说明](docs/CLI.md)。

### 方式二：通过本地外部 MCP 接入（Codex / Claude Code / Qoder）

1. 在 RShell GUI 打开 **工具 → MCP 设置**，启用本地服务、新建客户端连接，并在 **权限管理** 与 **命令规则** 中配置会话权限和白名单/黑名单。
2. 切到已打开的目标终端标签，回到 **接入方式** 点击 **绑定当前标签** 和 **复制 MCP 配置**（复制内容包含 `rshell.exe` 与配置目录的绝对路径及连接 UUID）。
3. 将配置添加到对应 AI 工具：
   - **Claude Code**：执行命令添加 stdio 服务（将路径和连接 UUID 替换为 RShell 中复制的实际值）：
     ```powershell
     claude mcp add --transport stdio rshell -- "C:\Path\To\rshell.exe" --mcp-server --connection "<连接UUID>" --config-dir "C:\Path\To\Config"
     ```
   - **Codex**：在 `~/.codex/config.toml` 中添加对应 stdio 配置（或使用 `codex mcp add`）：
     ```toml
     [mcp_servers.rshell]
     command = "C:\\Path\\To\\rshell.exe"
     args = ["--mcp-server", "--connection", "<连接UUID>", "--config-dir", "C:\\Path\\To\\Config"]
     ```
   - **Qoder**：在 Qoder 的 MCP 配置中直接粘贴 RShell「复制 MCP 配置」生成的 `mcpServers` JSON 片段并重载连接。

更多权限模型、审批流程、命令黑白名单与审计说明见 [外部 AI 的 MCP 配置](docs/MCP连接方案.md)。

## 项目状态与平台说明

- **实现与验收状态**：各项能力的已实现、已验证与待验收清单分开记录于 [当前状态](docs/STATUS.md)。
- **macOS 历史版本**：macOS GUI 已停止维护，不再提供新版本打包与发布，历史说明见 [macOS 文档](docs/MACOS.md)。

## 本地构建与测试

需安装 Rust 工具链与 Windows 构建环境，常用脚本位于 `scripts/`：

```powershell
# 开发运行
.\scripts\dev.ps1

# 运行测试（提交交付前执行）
.\scripts\test.ps1

# 构建发布产物
.\scripts\build.ps1

# 构建 Debug 测试目录（不打压缩包）
.\scripts\build.ps1 -DebugBuild -Package
```

更多本地测试、烟雾测试与截图验证步骤见 [本地测试指南](docs/LOCAL_TESTING.md)。

## 文档索引

仓库默认忽略 `docs/`。下方指向该目录的链接仅在本地有对应文档时可用。便携包和安装器在缺少这些文档时仍可构建。

- [当前状态](docs/STATUS.md) — 已实现、已验证与待验收清单
- [项目架构](docs/ARCHITECTURE.md) — 项目模块划分与结构说明
- [快捷键](docs/SHORTCUTS.md) — 常用快捷键与自定义说明
- [会话树排序与移动](docs/SESSION_TREE.md) — 分组、拖拽与排序规则
- [SSH 隧道](docs/TUNNELS.md) — 本地/远程转发与 SOCKS5 配置
- [命令行 CLI](docs/CLI.md) — `rshell-cli.exe` 用法与权限开关
- [RShell CLI Skill](skills/rshell-cli/README.md) — 面向 Codex / Claude Code / Qoder 的内置 Agent Skill（[SKILL.md](skills/rshell-cli/SKILL.md)）
- [外部 AI 的 MCP 配置](docs/MCP连接方案.md) — MCP 接入、权限与审计历史
- [JumpServer 集成方案](docs/JumpServer集成方案.md) — 资产同步与认证说明
- [Agent 组件说明](docs/AGENT_COMPONENT.md) — Agent 下载与使用说明
- [本地测试指南](docs/LOCAL_TESTING.md) — 单元、回环及 GUI 验证步骤
- [打包与发布](docs/RELEASING.md) — 推送 `main` 后自动构建，新版本自动发布

## 支持项目

如果 RShell 对你有帮助，欢迎通过提交 Issue、分享使用体验或贡献代码支持项目。

## 许可证

RShell 自有代码采用 [PolyForm Noncommercial License 1.0.0](LICENSE)，允许非商业用途的使用、修改和分发；商业使用需另行取得授权。第三方依赖与字体遵循各自许可证。
