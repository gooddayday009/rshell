# GitHub 自动发布

推送到 `main` 后，`.github/workflows/release.yml` 自动测试并构建 Windows x64 安装包与便携包，四个文件作为 Actions artifact 留存。工作流读取 `Cargo.toml` 中的稳定版本 `X.Y.Z`；若该版本尚未发布，测试和构建通过后自动创建 `vX.Y.Z` Tag 并公开 Release。已发布的同版本不会覆盖，但后续 `main` 提交仍会构建。

## 发布步骤

1. 更新 `Cargo.toml` workspace 版本、`Cargo.lock` 及版本说明，检查并提交需要发布的代码。待发布提交必须包含工作流和所有本版改动。
2. 推送到 `main`，工作流自动启动；发布新版本前确认该版本号尚未使用：

```powershell
git push origin main
```

3. 在 GitHub Actions 查看 `Release Windows`。工作流使用 `actions/checkout@v6` 拉取代码，准备 Rust stable 和 NSIS（优先复用 Runner 预装 NSIS，缺失时回退到 Chocolatey / winget），运行 `scripts/test.ps1`（格式检查、严格 Clippy、常规测试），再构建便携 ZIP 和安装 EXE。GitHub 托管环境不运行窗口冒烟测试；测试线程数设为 2，减少既有 GUI 单元测试的并发压力。
4. 工作流上传四个 Actions artifact 文件并校验两个包的 SHA256。若当前版本尚无 Release（或存在上次中断遗留的草稿），会清理残留草稿、补齐版本 Tag、生成发布说明、上传两个包及各自的 `.sha256` 文件并公开 Release；已包含附件的正式 Release 不会覆盖。

仓库必须启用 GitHub Actions，并允许工作流使用 `contents: write`。使用 GitHub 自动提供的 `GITHUB_TOKEN`，无需添加个人访问令牌。组织策略仍可能限制权限。测试或构建失败会阻止发布。需要窗口冒烟验证时，在本地运行 `scripts/test.ps1 -Smoke`。

## 失败与重试

- 测试或构建失败：查看失败步骤日志；修复并推送到 `main` 后自动重试。若失败版本的 Tag 已指向旧提交且尚未发布，应升级 `Cargo.toml` 使用新版本号；不要移动已经公开发布的 Tag。
- 创建/上传中断遗留草稿：重新运行工作流会自动清理同版本的残留草稿后重建，无需手动删除草稿；已公开且含附件的正式版本不会被覆盖。
- 上传成功但公开失败：检查草稿包含四个附件且校验正确后，可在 GitHub 手动公开。
- 不要将同一版本重新构建的包覆盖到已发布版本；修复应使用新版本号。

## 范围与验收

默认发布轻量安装包和便携包，不包含 Agent SDK。组件独立发布流程见 [Agent 组件说明](AGENT_COMPONENT.md)。离线完整包不在本工作流范围内。

安装包仍未签名；SHA256 仅校验文件一致性，不提供发布者身份认证。自动构建和本机 russh 测试不替代真实 Linux/OpenSSH、干净 Windows 安装升级、真实输入法及全屏应用等人工验收。

`main` 自动触发、Actions artifact 和 Release 发布需以本次 GitHub 运行结果验收；匿名下载仍需单独核对。

## macOS 历史版本

macOS GUI 已停止维护，macOS 打包脚本和 CI 工作流已移除。旧版使用说明见 [macOS 历史文档](MACOS.md)。
