# 无界面 SSH / SFTP CLI

`rshell-cli.exe` 是独立 Rust 控制台入口，不会创建 GUI、PTY 或交互 Shell。GUI 仍由 `rshell.exe` 启动。stdout/stderr 流式输出。支持普通 SSH 的 exec 与 SFTP，也支持 JumpServer SSH 命令、目录列举和单文件传输。

## 构建与帮助

```powershell
cargo build --locked -p rshell --bin rshell-cli
.\target\debug\rshell-cli.exe --help
.\target\debug\rshell-cli.exe --version
```

`scripts/build.ps1` 同时构建 GUI 和 CLI；ZIP 和 NSIS 安装包包含 CLI 及本说明。NSIS 安装器默认勾选“加入用户 PATH（命令行工具）”组件，把安装目录写入当前用户 `PATH`（去重，不覆盖已有条目，卸载时移除）；可在安装组件页取消，便携 ZIP 不修改 PATH。加入 PATH 不启用 CLI，执行前仍需按下面的开关说明显式启用。真实安装、升级验收仍待完成。

## 使用已保存的会话

**先在 RShell GUI 的“设置 → 会话”勾选“启用命令行（CLI）”。**新配置及缺少该字段的旧配置均默认关闭。开关针对所选配置目录保存；下面的命令示例只有在对应配置已显式启用时才执行。

以下示例的“测试服务器”应替换为自己的 SSH 会话完整名称或 UUID；名称重复时必须使用 UUID，可从 `config.json` 的 `profiles[].id` 查看。未提供标准输入密码时，读取该会话已有的加密凭据；无凭据的密码会话会立即报错，不弹出输入窗口，也不把密码写入配置或日志。

```powershell
# 完整远端命令作为 -- 后的一个参数，原样发送到远端 SSH exec
.\target\debug\rshell-cli.exe exec --profile '测试服务器' -- 'uname -a'
$LASTEXITCODE

.\target\debug\rshell-cli.exe sftp ls --profile '测试服务器' --json -- '/tmp'
.\target\debug\rshell-cli.exe sftp upload --profile '测试服务器' -- 'D:\data\report.txt' '/tmp/report.txt'
.\target\debug\rshell-cli.exe sftp download --profile '测试服务器' -- '/tmp/report.txt' 'D:\data\received.txt'
```

PowerShell 单引号包住命令可避免本机变量和表达式提前展开。CLI 不拼接多个命令参数，也不推断远端 Shell、权限或工具。远端输出原样写入 stdout/stderr；CLI 不执行输出中的本机操作。命令只通过 SSH `exec` 请求发送；不附加回车、不使用终端解析器、不触发 ZMODEM。远端 stdin 关闭，因此需要交互输入或 TTY 的程序不适用。

## 直接连接与认证

直接连接要求同时指定 `--host` 与 `--user`，端口默认为 22；可加 `--identity` 使用私钥。`--profile` 不能与 `--host/--user/--port/--identity` 混用，防止把一个会话的已保存凭据发送到另一目标。

```powershell
.\target\debug\rshell-cli.exe exec --host 192.0.2.10 --user operator --port 22 --identity 'D:\keys\test_ed25519' -- 'id'
```

192.0.2.10 为文档示例地址，请替换为有权限访问的目标。无口令私钥不需要额外输入。密码或加密私钥口令使用 `--password-stdin`，只读取标准输入的第一行，要求 UTF-8，最多 16384 字节，去除末尾 LF/CRLF、保留其他空格。不支持命令行明文密码参数，也不接受在会回显的控制台中直接输入。可由自己的凭据工具通过管道提供该行；不要将真实密码写进命令历史或脚本。

PowerShell 7 的交互示例（既有凭据工具可替代此输入过程）：

```powershell
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$secret = Read-Host 'SSH 密码或私钥口令' -MaskInput
try {
    $secret | .\target\debug\rshell-cli.exe exec --host 192.0.2.10 --user operator --password-stdin -- 'id'
} finally {
    Remove-Variable secret
}
```

上述 PowerShell 示例会在短暂的进程内存中使用明文变量。CLI 可复用 GUI 已保存的本机凭据。Windows 上新保存的凭据绑定当前用户和系统盘设备序列号。SSH 服务端发起需要用户操作的键盘交互挑战时，CLI 会提示在 RShell 窗口中连接并完成验证。SSH Agent 和 CLI 密码交互提示尚未实现。

## 通过 JumpServer 连接资产

在 RShell 的「选项 → JumpServer 堡垒机配置」保存 API、KoKo 及组织设置。在会话管理器查看资产详情中的 UUID。可在登录时选择「记住登录状态」，让 CLI 读取当前用户受保护的登录状态。

```powershell
rshell-cli exec --jumpserver-asset '00000000-0000-0000-0000-000000000030' --jumpserver-account 'deploy' -- 'id'
```

资产 UUID 必须存在于当前组织的实时授权列表。一个可连接账号时自动选择，多个账号时按 GUI 的默认账号优先级匹配，或用 `--jumpserver-account` 指定唯一匹配的别名或用户名。CLI 重新检查账号权限，再请求一次性连接令牌。SSH 连接指向已配置的 KoKo，继续执行主机密钥首次信任及变更阻断。

如需本次登录，可用上文的掩码输入示例把 JumpServer **登录密码**传给 `--password-stdin`。未找到已保存的登录状态且启用了「记住密码」时，CLI 也可读取该密码发起登录。已保存登录过期、服务端要求 MFA 或登录审批时，请先在 GUI 完成并选择「记住登录状态」。需要手动输入目标账号凭据、连接审批或二次认证的资产须按服务端提示处理。

`exec` 要求 KoKo 允许无 PTY 的 SSH exec。真实环境可按 [JumpServer v4.10.2 社区版连接讨论](https://github.com/jumpserver/jumpserver/issues/15628) 对照服务端提示。

### JumpServer SFTP

```powershell
$asset = '00000000-0000-0000-0000-000000000030'
rshell-cli sftp ls --jumpserver-asset $asset --jumpserver-account 'deploy' --json -- '/'
rshell-cli sftp upload --jumpserver-asset $asset --jumpserver-account 'deploy' -- 'D:\data\report.txt' '/report.txt'
rshell-cli sftp download --jumpserver-asset $asset --jumpserver-account 'deploy' -- '/report.txt' 'D:\data\received.txt'
```

CLI 使用 `sftp / sftp_client` 申请一次性凭据，在所配置的 KoKo 地址和端口请求 SFTP 子系统。资产需要授权 SFTP，选定账号需要连接权限，上传和下载分别检查相应权限。连接或操作被拒绝时直接返回错误。先列举 `/` 确认 KoKo 暴露的目录，后续路径均使用从该根目录开始的绝对路径。

上传使用临时文件和标准 SFTP 重命名发布，下载使用本地临时文件后发布。 [JumpServer 原生连接方式](https://github.com/jumpserver/jumpserver/blob/v4.10.19/apps/terminal/connect_methods.py#L24)

目录同步沿用同一连接参数。同步和预览均读取远端文件内容，需要下载权限。实际上传同步另外需要上传权限，若指定 `--delete` 还需要远端删除权限。下载方向的删除只作用于本地。

```powershell
rshell-cli sftp sync upload --jumpserver-asset $asset --jumpserver-account 'deploy' --dry-run --json -- 'D:\data\source' '/backup'
rshell-cli sftp sync download --jumpserver-asset $asset --jumpserver-account 'deploy' -- '/backup' 'D:\data\received'
```

上传同步在更新已有文件前检查服务端是否声明 `posix-rename@openssh.com`。缺少扩展时，该次同步在写入前停止。部分 KoKo 会声明扩展，但仍拒绝替换请求，此时 CLI 报错并保留临时文件供核对。

## 配置与主机密钥

配置目录优先级为 `--config-dir` > `RSHELL_CONFIG_DIR` > GUI 的默认用户配置目录。CLI 使用其中的 `config.json` 和现有凭据。首次遇到主机密钥时，验证公钥与指纹、取得 `instance.lock`、重新读取配置并保存信任，保存成功才继续认证；写锁不可用或落盘失败即停止。GUI 正在使用同一目录时，未知主机需先关闭 GUI 后重试；已记录且匹配的主机可以与 GUI 并行连接。密钥变化始终阻断，没有跳过校验参数。

CLI 不创建/修改保存的会话，不更新时间或偏好；仅首次主机信任需要写配置。当配置中启用本地命令历史（默认开启，可在「设置 → 命令历史」关闭）且命令未命中忽略正则时，`rshell-cli exec` 会在执行结束后通过 `command-history.lock` 跨进程文件锁向 `command-history.jsonl` 追加脱敏命令、远端退出码、耗时及有界输出摘要（头 15 行 + 尾 25 行，上限 4 KiB），便于在 GUI「历史」面板跨主机统一排查。已保存的隧道与空闲发送字符串不在 CLI 中启用。

## 默认关闭与安全边界

- CLI 执行 SSH 命令或任何 SFTP 操作前读取开关；关闭时返回 255，在读取已保存凭据、密码标准输入以及建立 SSH 连接之前拒绝。`--help`、`--version` 仍可用；没有 `--enable` 或跳过检查的命令行参数。
- 开关是 `config.json` 中默认值为 false 的 `cli_enabled`，由设置界面后台保存。关闭阻止新调用，不会中止已经启动的任务。`--config-dir` 或 `RSHELL_CONFIG_DIR` 选中的配置同样必须显式启用；新目录不会自动开启。
- CLI 是主动连接服务器的客户端，不创建 HTTP 服务或网络监听端口；即使保存的会话配置包含 SSH 隧道，CLI 也不会启动这些监听。
- 首次主机密钥按项目规则自动记录，后续变化会阻断；首次记录本身不能证明服务器身份。首次连接应使用可信网络，并通过可信渠道核验服务器指纹。
- 这不是 Windows 用户权限之外的安全隔离。已经取得同一 Windows 用户权限的恶意程序可能修改配置、调用已启用的 CLI，或使用该用户可解密的已保存凭据；此开关不能保证系统不会被入侵。启用即允许当前用户通过脚本使用相应 SSH 账号的权限，远端命令不会再弹 GUI 确认。
- 默认关闭、主机密钥变化阻断、密码不进入命令参数、明确的同步方向及显式 `--delete` 是本次实现的限制；没有完成独立安全审计或渗透测试。真实凭据与敏感目录仍需按操作系统账户和远端账号权限管理。

## 输出、退出码和传输边界

| 操作 | 输出 / 退出码 |
| --- | --- |
| `exec` | stdout 与 stderr 分开，成功收到退出状态时返回远端原码（Windows 32 位）；非零即远端失败 |
| `sftp ls` | 默认 TYPE/SIZE/NAME 列表；控制字符转义；`--json` 返回 path、entries 数组 |
| `sftp upload/download` | 成功无标准输出，退出码 0；错误在 stderr |
| `sftp sync upload/download` | 输出操作列表；`--json` 返回方向、根目录、dry_run/delete 标志及 operations；成功 0 |
| 用法错误 | 2 |
| 超时 | 124 |
| Ctrl+C | 130 |
| 连接、认证、传输、输出写入失败或无远端退出码 | 255 |

远端也可能返回 2/124/130/255；诊断时结合 stderr 判断。全操作默认 300 秒，可用 `--timeout 1..86400` 调整；内部连接和 I/O 还有更短的分阶段超时。取消或超时关闭 SSH 连接，但不保证远端进程已经终止；命令不会自动重试。Ctrl+C 监听已实现，真实控制台按键验收仍待完成。

`sftp upload/download` 只支持单个普通文件，源不能为目录、符号链接或特殊文件。源、目标都是完整路径，目标父目录必须存在。传输沿用 64 KiB 缓冲与临时 `.rshell-*.part` 文件；完成后发布，同名目标不覆盖。失败、取消或超时可能留下临时文件，须核对后自行清理；没有跨进程续传。目录列举最多 10000 项。递归及更新同名文件使用下面的 `sync`，文件权限/时间戳保留和 stdin 命令输入尚未实现。

## 目录同步

目录同步是一次性的单向操作，将**源目录中的内容**同步到目标根目录，不额外套一层源目录名。支持嵌套目录、空目录、中文及空格文件名。按两端文件的长度及完整 SHA-256 内容比较，跳过内容相同的文件，新增缺失文件，更新内容不同的同名文件；不是只按修改时间判断，也不是持续监控或双向冲突合并。

```powershell
$cli = '.\target\debug\rshell-cli.exe'

# 先预览上传差异，不写入同步目录
& $cli sftp sync upload --profile '测试服务器' --dry-run --json -- 'D:\data\source' '/srv/backup'

# 上传同步，默认保留目标端多余文件和目录
& $cli sftp sync upload --profile '测试服务器' --timeout 1800 -- 'D:\data\source' '/srv/backup'

# 下载同步，同样默认保留本地目标多余内容
& $cli sftp sync download --profile '测试服务器' -- '/srv/backup' 'D:\data\received'

# 可选镜像删除：建议先查看待删除的具体相对路径
& $cli sftp sync upload --profile '测试服务器' --dry-run --delete -- 'D:\data\source' '/srv/backup'
& $cli sftp sync upload --profile '测试服务器' --delete -- 'D:\data\source' '/srv/backup'
```

`--delete` 仅用于 `sync`，删除方向始终指向目标端：upload 删除远端目标的多余条目，download 删除本地目标的多余条目。没有该参数就不删除。空源目录加 `--delete` 会清空目标目录内的普通文件和子目录，但保留目标根目录。文件与目录同名冲突不会通过删除来解决，而是在执行前报错。

普通输出包括 PLAN/DONE 标志和操作表；JSON 的 `operations` 包含 `kind`、`path`、`bytes`。`kind` 为 `mkdir/create/update/skip/delete_file/delete_dir`；`path` 相对于所选根目录，空字符串表示根目录本身。`--dry-run` 会连接服务器、读取两端完整文件内容计算差异，但不创建或更新同步目录、不删除文件；首次连接的主机信任配置仍按前述规则保存。大目录可能需要增加 `--timeout`。

同步前完整扫描两端目录。单棵目录树最多 10000 项（含根目录）、32 层子路径，相对路径最多 4096 UTF-8 字节；传输、哈希使用 32 KiB 数据块。目标根可以不存在，但其父目录必须存在；远端根必须为绝对路径。根路径不接受 `..`；不跟随符号链接、Windows 重解析点或特殊文件，拒绝 Windows 不安全文件名及大小写冲突。镜像删除不允许使用本地盘符/共享根或远端 `/` 作为目标。

每个新增/更新文件先写入目标同目录的 `.rshell-sync-*.part`，核对内容、源文件及原目标后发布。上传替换已有文件要求服务端声明 `posix-rename@openssh.com` v1；不支持时正式同步在修改文件前报错，预览仍可使用。扩展采用 [OpenSSH 官方协议定义](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL)；客户端不会先删除旧文件再上传。新文件沿用不覆盖发布，下载替换使用本地同目录重命名。当前不保留原权限或时间戳，更新可执行文件等场景需自行核对权限。

只有新增、更新全部完成且重新扫描确认两端未变化后，才执行镜像删除；逐项复核后先删文件、再删空目录，不调用递归删除。扫描错误、传输失败、内容变化或取消会终止操作。同步不是整棵目录的事务或文件系统快照：中途失败时先前完成的条目仍保留，临时文件可能残留，已完成的删除不能回滚；操作期间应停止其他进程修改源/目标目录。进程取消、连接断开或异常退出后不自动重放、不跨进程续传。

## 验证

```powershell
cargo test --locked -p rshell-core --test headless
cargo test --locked -p rshell-core --test sftp_sync
cargo test --locked -p rshell --bin rshell-cli --test cli
.\scripts\test.ps1
```

测试使用回环地址、随机端口、虚构认证和 `target/test-artifacts` 下的临时配置。覆盖跨进程命令/输出/退出码、SFTP 二进制往返、拒绝覆盖、主机密钥信任与变更、认证失败、超时及连接释放；本机 russh 服务不代表真实 Linux/OpenSSH 兼容性验收通过。当前验证结果与待完成项见 [开发状态](STATUS.md)。
