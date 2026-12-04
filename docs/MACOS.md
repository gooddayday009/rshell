# macOS 历史文档

自 2026-12-04 起停止维护 macOS GUI，停止构建和发布 macOS 安装包。本页保留旧版使用说明。

历史适配范围包括原生 Rust/egui 窗口、系统 zsh 登录交互终端、SSH/SFTP 共用连接层、中文字体回退、Command+C/V 复制粘贴与 macOS 钥匙串保护。历史构建面向 macOS 12+ 的 Apple Silicon 与 Intel。

Windows 专用的 Agent SDK“会执行”选项及组件下载入口在 macOS 隐藏。旧版提供通用 AI 问答、命令建议及经确认执行单行草稿。

## 历史安装包

旧包文件名为 `RShell-<版本>-macos-arm64.zip` 或 `RShell-<版本>-macos-x64.zip`，附 SHA-256 文件。已有 ZIP 的用户可将解压出的 `RShell.app` 拖入“应用程序”。CLI 位于 `RShell.app/Contents/MacOS/rshell-cli`。

历史包使用 ad-hoc 签名。Developer ID 签名、公证及 Gatekeeper 首次启动流程的验收仍待完成。

## 本地终端与凭据

本地终端固定启动 `/bin/zsh -l -i`，设置 `TERM=xterm-256color`，会加载用户 zsh 初始化文件；连接状态代表进程已启动，不保证用户初始化脚本已完成。远端 SSH Shell 不由本地系统推断。Ctrl+C 保留终端中断，Command+C 复制选区，Command+V 粘贴，多行粘贴仍需确认。

默认配置目录由 `directories::ProjectDirs` 按 macOS 规则定位，也可使用 `RSHELL_CONFIG_DIR` 指定隔离目录。会话密码、模型 API Key、托管私钥和聊天历史文件使用 AES-256-GCM；随机主密钥保存在当前用户钥匙串，UUID 绑定作为认证数据。JumpServer 密码和令牌直接存入钥匙串。访问拒绝或解锁失败会返回错误，不回退到明文。钥匙串与加密文件需同时保留。Windows 与 macOS 之间可用受主密码保护的新版 `.rsh` 备份迁移会话及已保存的 SSH 密码。私钥可通过带口令的私钥导出和导入迁移。

手动排查时可在已解锁钥匙串的 Mac 上运行 `bash scripts/test-macos.sh --credentials`。常规回归中的聊天持久化测试也会访问钥匙串，可能提示授权。测试会创建应用主密钥和临时测试凭据。
