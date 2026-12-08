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
<img width="1584" height="931" alt="image" src="https://github.com/user-attachments/assets/7db47a59-5767-432d-9305-a657afb6ed6b" />

## 目录

- [项目简介](#项目简介)
- [核心功能](#核心功能)
- [下载与安装](#下载与安装)
- [项目状态与平台说明](#项目状态与平台说明)
- [本地构建与测试](#本地构建与测试)
- [文档索引](#文档索引)
- [支持项目](#支持项目)
- [许可证](#许可证)

## 项目简介

RShell 将本地 Shell、远程连接、文件传输和 AI 辅助操作集中在一个原生工作区。通过会话管理器组织连接，并使用可停靠面板调整布局。具体实现及验收范围见[项目状态](docs/STATUS.md)。

## 核心功能

### 后量子凭据加密与安全

- **ML-KEM-1024 后量子保护**：Windows 上新保存的会话密码、托管私钥及私钥口令、模型 API Key 与 JumpServer 凭据（含登录密码与令牌），均采用 **ML-KEM-1024** 后量子密钥封装机制保护数据密钥，再以 **AES-256-GCM** 加密落盘。
- **硬件与用户绑定**：解封装密钥由 Windows DPAPI 结合当前用户与系统盘硬件标识（序列号 / VPD / 磁盘签名）共同保护，防止凭据文件脱离本机后被离线解密；更换系统盘或 Windows 用户后需重新录入或通过加密备份恢复。
- **加密会话迁移（`.rsh`）**：通过「文件 → 导入/导出 → 导出全部 RShell 会话 (.rsh)…」设置至少 16 位主密码，使用 **Argon2id + AES-256-GCM** 加密导出全部会话配置及已保存的 SSH 登录密码，便于跨设备安全迁移（私钥及口令、主机信任、目录分组、JumpServer 登录和模型密钥需在目标设备单独配置；`.xts` 仅交换 Xshell 配置）。
- **主机密钥与执行边界**：SSH 首次连接自动记录主机密钥，密钥变更时强制阻断；AI 建议命令仅作为可编辑草稿展示，执行前须逐次人工确认。

### 本地终端与本地工具链

- **开箱即用的内置 Shell（默认）**：启动页、新建标签和断线回退默认运行 **RShell 内置 Shell（rubash，`rshell-shell.exe`）**，不依赖 Git for Windows，提供本机目录提示符与 Bash 兼容语法；安装目录或便携包需同时保留 `rshell.exe`、`rshell-cli.exe` 与 `rshell-shell.exe`。
- **多本地 Shell 切换**：可在「设置 → 会话 → 默认 Shell」切换为本机 **Git Bash**（默认以 `--noprofile --norc -i` 快速启动，需本机已安装 Git for Windows）或 **本地 PowerShell**，并支持自定义程序路径与自动检测。
- **断线无缝回退本地**：远端会话断开后，原终端滚动历史默认保留；按回车即可在原标签切回默认本地 Shell，点击工具栏“重新连接”可恢复原远端连接。
- **本地命令行 CLI（`rshell-cli.exe`）**：面向本机脚本与自动化流程，支持 SSH 远程命令、SFTP 传输、按内容同步目录及 JumpServer 目标操作。默认关闭，需在「设置 → 会话」显式开启，详见 [CLI 使用说明](docs/CLI.md)。
- **本地外部 MCP 与审计**：在「选项 → MCP 设置」中支持外部 AI 客户端通过 stdio 接入已绑定的终端，提供连接和会话授权、支持正则的命令白名单和黑名单、可配置审批开关及本地调用记录，已提交命令同步纳入跨主机命令历史。详见 [MCP 配置说明](docs/MCP连接方案.md)。
- **本地跨主机命令历史与故障排查**：独立于远端服务器 `history`，在本机有界保存终端、粘贴、`rshell-cli exec`、MCP 与 AI 执行过的脱敏命令及报错输出摘要（滚动上限 5 MiB × 3）。默认自动静默 `vim` / `less` / `htop` 等备用屏幕（`ALT_SCREEN`）内部编辑按键，并自动丢弃 `sudo` / `ssh` 等无回显口令输入；支持 `Ctrl+Shift+H` 快速检索、仅看报错、跨主机事故时间轴、不自动回车的安全草稿回填与一键发往 AI 排查。

### 远程连接与工作区

- **多协议远程连接**：支持 SSH、Telnet、串口及 JumpServer 堡垒机资产同步与连接。SSH 支持密码、托管/文件私钥、多轮键盘交互认证（含二次验证码）、60 秒默认保活（全局或单会话配置），以及本地/远程端口转发与 SOCKS5 隧道，详见 [SSH 隧道说明](docs/TUNNELS.md)。
- **现代化顶栏与自由停靠分屏**：保留 Windows 原生标题栏，应用内合并为 2 层现代顶栏（集成 7 组菜单、居中快速连接胶囊、快捷会话与「三组件 / 左右 / 靠右 / 专注」一键预设）。会话管理器、SFTP 文件、本地命令历史、AI 对话与多终端均作为可停靠组件，支持任意行列分屏、单列多层堆叠、标签合并、分割线缩放、边缘自动折叠与浮窗，并记住上次布局。
- **会话管理与终端体验**：支持文件夹分组、会话树拖拽排序和快速搜索。快捷栏可右键查看会话信息，点击「管理」可添加、移除和调整顺序。支持深浅主题、平滑滚动与历史回看。终端内 `Ctrl+V` 透传给远端应用，粘贴使用 `Ctrl+Shift+V` 或 `Shift+Insert`。详见 [会话树说明](docs/SESSION_TREE.md) 与 [快捷键列表](docs/SHORTCUTS.md)。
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

- [当前状态](docs/STATUS.md) — 已实现、已验证与待验收清单
- [项目架构](docs/ARCHITECTURE.md) — `rshell-app` / `rshell-core` / `rshell-terminal` 分层说明
- [快捷键](docs/SHORTCUTS.md) — 常用快捷键与自定义说明
- [会话树排序与移动](docs/SESSION_TREE.md) — 分组、拖拽与排序规则
- [SSH 隧道](docs/TUNNELS.md) — 本地/远程转发与 SOCKS5 配置
- [命令行 CLI](docs/CLI.md) — `rshell-cli.exe` 用法与权限开关
- [外部 AI 的 MCP 配置](docs/MCP连接方案.md) — MCP 接入、权限与审计历史
- [JumpServer 集成方案](docs/JumpServer集成方案.md) — 资产同步与认证说明
- [Agent 组件说明](docs/AGENT_COMPONENT.md) — Agent 下载与使用说明
- [本地测试指南](docs/LOCAL_TESTING.md) — 单元、回环及 GUI 验证步骤
- [打包与发布](docs/RELEASING.md) — GitHub Actions 自动打包与发布流程

## 支持项目

如果 RShell 对你有帮助，欢迎通过提交 Issue、分享使用体验或贡献代码支持项目。

## 许可证

RShell 自有代码采用 [PolyForm Noncommercial License 1.0.0](LICENSE)，允许非商业用途的使用、修改和分发；商业使用需另行取得授权。第三方依赖与字体遵循各自许可证。
