# RShell CLI (`rshell-cli`) 完整参数与排错参考

本文档与 RShell 源码 `crates/rshell-app/src/cli/{options,main,jumpserver}.rs` 及 `docs/CLI.md` 保持一致。

## 1. 命令总览

| 子命令 | 别名 / 形态 | 说明 |
| --- | --- | --- |
| `rshell-cli search [--json] [-- <关键词>]` | `ls` / `jumpserver search` / `jumpserver ls` | 搜索本地已保存 SSH 会话与已配置 JumpServer 授权资产 |
| `rshell-cli exec [连接参数] -- "<完整命令>"` | — | 通过 SSH `exec` 执行单条非交互命令 |
| `rshell-cli sftp ls [连接参数] [--json] -- <远端目录>` | — | 列举远端目录（最多 10000 项） |
| `rshell-cli sftp upload [连接参数] -- <本地文件> <远端文件>` | — | 上传单个普通文件（不覆盖同名目标） |
| `rshell-cli sftp download [连接参数] -- <远端文件> <本地文件>` | — | 下载单个普通文件（不覆盖同名目标） |
| `rshell-cli sftp sync upload [连接参数] [--dry-run] [--delete] [--json] -- <本地目录> <远端目录>` | — | 单向按内容同步本地目录到远端 |
| `rshell-cli sftp sync download [连接参数] [--dry-run] [--delete] [--json] -- <远端目录> <本地目录>` | — | 单向按内容同步远端目录到本地 |
| `rshell-cli jumpserver login [登录参数] [--password-stdin] [--mfa-stdin] [--remember-login] [--json]` | — | 登录 JumpServer 并可选保存受保护登录状态 |
| `rshell-cli --help` / `-h` | — | 查看帮助（CLI 未启用时也可用） |
| `rshell-cli --version` / `-V` | — | 查看版本（CLI 未启用时也可用） |

## 2. 参数详解与组合规则

### 连接参数（`exec` / `sftp`）

| 参数 | 说明 |
| --- | --- |
| `--profile <名称\|UUID\|IP>` | 优先按 UUID → 完整名称 → IP 匹配本地 SSH 会话；未命中且已配置 JumpServer 时自动转为 JumpServer 资产解析（若同时指定 `--jumpserver-ip` 或 `--jumpserver-account`，会跳过本地会话直接走 JumpServer） |
| `--jumpserver-asset <UUID\|IP\|名称>` | 显式指定 JumpServer 资产（不能与 `--profile` 混用） |
| `--jumpserver-ip <IP>` | 按名称匹配 JumpServer 资产时用于确认目标 IP；非交互环境按名称匹配必填 |
| `--jumpserver-account <别名\|用户名>` | 指定 JumpServer 授权账号，须唯一匹配；多账号且默认账号规则无法唯一命中时必填 |
| `--password-stdin` | 从 stdin 第一行读取 SSH 密码、私钥口令或 JumpServer 登录密码（UTF-8，最多 16384 字节，去除尾随 LF/CRLF，保留空格，拒绝可回显 TTY） |
| `--mfa-stdin` | JumpServer 要求 MFA 时从 stdin 下一行读取验证码（最多 256 字节，拒绝可回显 TTY） |
| `--mfa-type <类型>` | 指定 MFA 方式：`otp`、`sms`、`email`、`otp_radius`、`mfa_custom`；服务端提供多种方式时必填 |

> 普通直连参数（`--host`、`--user`、`--port`、`--identity`）会被 CLI 在读取凭据和联网前拒绝，并提示使用系统 `ssh` / `sftp`。

### JumpServer 登录参数（仅 `jumpserver login` 可用）

| 参数 | 说明 |
| --- | --- |
| `--jumpserver-url <HTTPS根地址>` | Web / API 根地址（未提供时沿用已保存配置） |
| `--jumpserver-ssh-host <主机>` | KoKo SSH 入口主机 |
| `--jumpserver-ssh-port <端口>` | KoKo SSH 端口，范围 `1-65535`，默认 `2222` |
| `--jumpserver-user <用户名>` | JumpServer 登录用户名 |
| `--jumpserver-org <组织UUID>` | 多组织场景下指定目标组织 |
| `--remember-login` | 登录成功后保存实例配置与受保护登录态；不保存本次输入的密码与验证码。切换实例/用户/组织/KoKo 时自动失效旧身份凭据 |

### 通用参数

| 参数 | 适用命令 | 说明 |
| --- | --- | --- |
| `--config-dir <目录>` | 全部操作命令 | 覆盖配置目录；优先级：`--config-dir` > `RSHELL_CONFIG_DIR` > 默认配置目录（`%APPDATA%\RShell\RShell\config`） |
| `--timeout <秒>` | 全部操作命令 | 整体操作超时，默认 `300`，范围 `1-86400` |
| `--json` | `search`、`sftp ls`、`sftp sync`、`jumpserver login` | 结构化 JSON 输出 |
| `--dry-run` | `sftp sync` | 连接远端计算完整差异但不修改目录和文件 |
| `--delete` | `sftp sync` | 删除目标端多余文件和空目录（默认保留） |

### 参数校验规则

- 同一参数不能重复传入。
- 命令与路径必须放在 `--` 之后（仅 `search` 允许单个不以 `-` 开头的位置参数不写 `--`）。
- `exec` 的命令不能为空白，上限 `65536` UTF-8 字节，不能包含 `NUL`。
- `search` 仅允许搭配 `--json`、`--password-stdin`、`--mfa-stdin`、`--mfa-type`、`--config-dir`、`--timeout`，最多 1 个关键词。

## 3. `--json` 输出结构

### `rshell-cli search --json`

```json
[
  {
    "source": "local",
    "name": "prod-api-01",
    "address": "10.0.1.10",
    "id": "00000000-0000-0000-0000-000000000001"
  },
  {
    "source": "jumpserver",
    "name": "k8s-node-01",
    "address": "10.0.2.20",
    "id": "00000000-0000-0000-0000-000000000030"
  }
]
```

### `rshell-cli sftp ls --json`

```json
{
  "path": "/var/log",
  "entries": [
    { "name": "nginx", "directory": true, "size": 4096 },
    { "name": "syslog", "directory": false, "size": 102400 }
  ]
}
```

### `rshell-cli sftp sync ... --json`

```json
{
  "upload": true,
  "dry_run": true,
  "delete": false,
  "local": "D:\\data\\source",
  "remote": "/srv/backup",
  "operations": [
    { "kind": "mkdir", "path": "sub", "bytes": 0 },
    { "kind": "create", "path": "sub/new.txt", "bytes": 128 },
    { "kind": "update", "path": "app.conf", "bytes": 512 },
    { "kind": "skip", "path": "unchanged.bin", "bytes": 4096 },
    { "kind": "delete_file", "path": "old.txt", "bytes": 0 },
    { "kind": "delete_dir", "path": "empty_old", "bytes": 0 }
  ]
}
```

- `kind` 枚举：`mkdir`、`create`、`update`、`skip`、`delete_file`、`delete_dir`。
- `path` 相对于所选同步根目录，空字符串 `""` 表示根目录本身。

### `rshell-cli jumpserver login --json`

- **stderr（等待认证输入事件）**：
  - `{"status":"input_required","field":"password","channel":"stdin"}`
  - `{"status":"input_required","field":"mfa_code","mfa_type":"otp","channel":"stdin"}`
- **stdout（登录成功）**：
  - `{"status":"logged_in","remembered":true}`

## 4. 关键运行边界

### 主机密钥与单实例锁

- 首次连接未知主机：自动校验公钥/指纹 → 获取配置目录 `instance.lock` → 重读并写入信任配置 → 成功落盘后继续认证。
- **若 RShell GUI 正在运行并占用同一配置目录**：未知主机的首次连接会因锁占用而失败，需先关闭 GUI 或在 GUI 中完成首次连接；**已记录且匹配的主机可与 GUI 并行使用**。
- 已知主机密钥变化时强制阻断，**没有**跳过主机密钥校验的参数。

### SFTP 与目录同步限制

- 单文件 `upload` / `download`：仅支持普通文件（拒绝目录、符号链接、特殊文件）；目标父目录须已存在；不覆盖同名目标；使用 64 KiB 缓冲与 `.rshell-*.part` 临时文件，失败或超时可能残留 `.part` 文件需人工核对清理；不支持跨进程断点续传。
- 目录同步 `sync`：
  - 单棵目录树上限：**10000 项**（含根目录）、**32 层**子路径、相对路径最长 **4096 UTF-8 字节**。
  - 传输与 SHA-256 哈希块大小 32 KiB；临时文件为 `.rshell-sync-*.part`。
  - 远端根目录必须为绝对路径，不接受 `..`；不跟随符号链接、Windows 重解析点或特殊文件；拒绝 Windows 不安全文件名和大小写冲突。
  - `--delete` 禁止以远端 `/` 或本地盘符/共享根作为目标。
  - 上传覆盖同名文件要求服务端支持 `posix-rename@openssh.com` v1（客户端不会先删旧文件再上传）；若不支持，正式同步会在写入前报错（`--dry-run` 仍可用）。
  - 执行顺序：先完成全部新增与更新 → 重新扫描确认两端未发生外部变更 → 最后先删文件再删空目录（无事务回滚，同步期间避免其他进程修改源/目标目录）。
  - 当前不保留文件权限与时间戳。

### 本地命令历史与隧道

- 当本地命令历史开启（默认开启）时，`rshell-cli exec` 会自动记录脱敏后的命令、退出码、耗时及最后 1000 字符输出摘要，可在 RShell GUI「历史」（`Ctrl+Shift+H`）跨主机查看。
- 已保存会话中配置的 SSH 隧道和空闲保活发送字符串不会在 CLI 中启用。

## 5. 退出码与常见排错

| 退出码 | 含义 |
| --- | --- |
| `0` | 命令或操作成功 |
| `2` | CLI 参数解析或用法错误 |
| `124` | 达到 `--timeout` 超时（远端进程可能仍在运行，`.part` 临时文件可能残留） |
| `130` | Ctrl+C 中断取消 |
| `255` | CLI 未开启、连接/认证/授权/主机密钥/SFTP 失败或未收到远端退出码 |
| 其他值 | `exec` 透传远端命令返回的退出码（注意远端也可能返回 `2/124/130/255`，须结合 stderr 判断） |

### 常见错误排查表

| 报错关键词 / 现象 | 原因与处理 |
| --- | --- |
| `CLI 默认关闭` | 请用户在 RShell GUI「设置 → 会话」开启「启用命令行（CLI）」；若使用了 `--config-dir` / `RSHELL_CONFIG_DIR`，该目录对应配置也须显式开启 |
| `会话名称重复` / `IP ... 匹配到多个` | 先运行 `rshell-cli search --json`，改用返回项中的 UUID 作为 `--profile` |
| `按名称搜索 JumpServer 资产需要用 IP 确认` | 补充 `--jumpserver-ip <IP>`，或改用 `--profile '<UUID>'` / `--profile '<IP>'` |
| `无法唯一选择 JumpServer 授权账号` | 补充 `--jumpserver-account '<别名或用户名>'` |
| `该资产账号需要本次输入目标凭据` / 仅人脸/Passkey / 资产连接审批 | CLI 不支持交互式目标凭据、人脸或 Passkey，请在 RShell GUI 或 JumpServer 网页完成 |
| `没有可用的已保存密码` | 会话未保存密码或无托管私钥；在 GUI 保存凭据，或由用户通过受保护管道配合 `--password-stdin` 传入 |
| `不允许在可回显终端输入` | `--password-stdin` / `--mfa-stdin` 必须使用重定向或管道（如 PowerShell `Read-Host -MaskInput \| ...`） |
| `KoKo 无 PTY 的 SSH exec 未完成` | 检查 JumpServer KoKo 是否允许无 PTY 的 SSH exec 及资产/账号权限 |
| 上传同步提示缺少 `posix-rename@openssh.com` | 目标 SFTP 服务端（或部分 KoKo）不支持原位替换，需改为下载排查、目标路径写入新文件或通过 `exec` 配合处理 |
| 未知主机首次连接时报锁占用 | RShell GUI 正在占用同一配置目录，先关闭 GUI 后重试，或先在 GUI 完成首次连接保存主机指纹 |
| 主机密钥变更阻断 | 核验服务器指纹是否合法变更；确认安全后由用户在 RShell GUI「主机密钥管理器」中人工处理旧记录 |
| 命令无法识别 `search` 或 `jumpserver login` | 运行 `rshell-cli --version` 检查已安装版本是否过旧，升级到最新版本或使用最新构建的二进制 |
