//! 界面语言：源码中的界面文字以简体中文为键，英文模式下通过词典映射。
//! 未收录的文字保持原样（回退为简体中文），因此可以逐步补充词典。
use rshell_core::config::Language;
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

static LANGUAGE: AtomicU8 = AtomicU8::new(0);

pub fn set_language(language: Language) {
    LANGUAGE.store(
        match language {
            Language::Zh => 0,
            Language::En => 1,
        },
        Ordering::Relaxed,
    );
}

pub fn language() -> Language {
    if LANGUAGE.load(Ordering::Relaxed) == 1 {
        Language::En
    } else {
        Language::Zh
    }
}

pub fn is_en() -> bool {
    language() == Language::En
}

/// 根据系统区域标识选择默认界面语言：中文或中国区域使用中文，其余使用英文。
pub fn language_from_locale(locale: &str) -> Language {
    let normalized = locale
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    if normalized == "zh"
        || normalized.starts_with("zh-")
        || normalized.ends_with("-cn")
        || normalized.contains("-cn-")
    {
        Language::Zh
    } else {
        Language::En
    }
}

/// 首次启动时按系统语言自动选择界面语言。
pub fn detect_system_language() -> Language {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
            fn GetUserDefaultUILanguage() -> u16;
        }
        let mut buf = [0u16; 85];
        // Buffer length matches Windows LOCALE_NAME_MAX_LENGTH (85).
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            let locale = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
            if !locale.trim().is_empty() {
                return language_from_locale(&locale);
            }
        }
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        if (lang_id & 0x03ff) == 0x04 {
            return Language::Zh;
        }
        Language::En
    }
    #[cfg(not(windows))]
    {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(key)
                && !value.trim().is_empty()
            {
                return language_from_locale(&value);
            }
        }
        Language::En
    }
}

/// 按当前语言返回界面文字；中文模式或词典未收录时返回原文。
pub fn tr(text: &str) -> &str {
    if language() == Language::Zh {
        return text;
    }
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| ENGLISH.iter().copied().collect())
        .get(text)
        .copied()
        .unwrap_or(text)
}

const ENGLISH: &[(&str, &str)] = &[
    // Common & units
    (" 分钟", " min"),
    (" 秒", " s"),
    (" 行", " lines"),
    (" 默认 ", " Default "),
    ("位", "bits"),
    ("确定", "OK"),
    ("取消", "Cancel"),
    ("保存", "Save"),
    ("关闭", "Close"),
    ("删除", "Delete"),
    ("删除…", "Delete…"),
    ("编辑", "Edit"),
    ("刷新", "Refresh"),
    ("复制", "Copy"),
    ("粘贴", "Paste"),
    ("应用", "Apply"),
    ("重置", "Reset"),
    ("完成", "Done"),
    ("清除", "Clear"),
    ("清空", "Clear"),
    ("显示", "Show"),
    ("隐藏", "Hide"),
    ("启用", "Enabled"),
    ("继续", "Continue"),
    ("停止", "Stop"),
    ("暂停", "Pause"),
    ("移除", "Remove"),
    ("拒绝", "Decline"),
    ("提示", "Notice"),
    ("名称", "Name"),
    ("类型", "Type"),
    ("属性", "Properties"),
    ("未知", "Unknown"),
    ("无", "None"),
    ("无 (None)", "None"),
    ("刚刚", "Just now"),
    ("浏览…", "Browse…"),
    ("配置", "Configure"),
    ("执行", "Run"),
    ("生成", "Generate"),
    ("导入", "Import"),
    ("导出", "Export"),
    ("断开", "Disconnect"),
    ("搜索…", "Search…"),
    ("上一个", "Previous"),
    ("下一个", "Next"),
    ("目标：", "Target: "),
    ("文件：", "File: "),
    ("组织：", "Organization: "),
    ("间隔：", "Interval:"),
    ("字符串：", "String:"),
    // Main app / header / tabs / dock
    ("新建会话", "New session"),
    ("新建文件夹", "New folder"),
    ("设置", "Settings"),
    ("清除搜索", "Clear search"),
    ("所有会话", "All sessions"),
    ("保存常用服务器", "Save frequently used servers"),
    (
        "新建会话可配置 SSH 或串口。\n内置 Shell 支持 Bash 兼容语法：",
        "Create a session for SSH or Serial.\nThe built-in shell supports Bash-compatible syntax:",
    ),
    ("SFTP 文件传输", "SFTP file transfer"),
    (
        "JumpServer 会话的 SFTP 尚未验收，请使用 JumpServer 文件管理。",
        "SFTP for JumpServer sessions is not verified yet. Use JumpServer file management.",
    ),
    (
        "请先连接 SSH 会话，再在此处浏览与传输远程文件。",
        "Connect an SSH session first to browse and transfer remote files here.",
    ),
    ("新建 SSH 会话…", "New SSH session…"),
    ("终端", "Terminal"),
    ("重新连接", "Reconnect"),
    ("断开连接", "Disconnect"),
    ("向右分屏", "Split right"),
    ("向下分屏", "Split down"),
    ("新选项卡", "New tab"),
    ("复制会话", "Duplicate session"),
    ("复制 SSH 渠道", "Duplicate SSH channel"),
    ("清屏", "Clear screen"),
    ("重命名…", "Rename…"),
    ("重命名", "Rename"),
    ("重命名标签", "Rename tab"),
    (
        "仅修改当前标签标题，保存的会话名称不变。",
        "Changes only this tab's title; the saved session name stays unchanged.",
    ),
    ("关闭当前标签", "Close current tab"),
    ("关闭其他标签", "Close other tabs"),
    ("关闭所有本地标签", "Close all local tabs"),
    ("关闭断开的连接", "Close disconnected tabs"),
    ("关闭所有标签", "Close all tabs"),
    ("关闭标签", "Close tab"),
    ("关闭空终端", "Close empty pane"),
    ("恢复默认", "Reset to default"),
    ("隐藏组件", "Hide panel"),
    ("在此分屏新建默认 Shell", "New default shell in this pane"),
    ("向左滚动标签", "Scroll tabs left"),
    ("向右滚动标签", "Scroll tabs right"),
    ("全部标签", "All tabs"),
    ("关闭组件", "Close panel"),
    ("弹出为浮窗", "Pop out as floating window"),
    ("折叠到侧边栏", "Collapse to side strip"),
    ("打开一个终端", "Open a terminal"),
    (
        "原生 Rust 桌面终端 · SSH 2 · 自由停靠分屏",
        "Native Rust desktop terminal · SSH 2 · Free docking",
    ),
    ("+ 打开默认 Shell", "+ Open default shell"),
    ("重新连接当前会话", "Reconnect the current session"),
    ("修改会话", "Edit session"),
    ("修改当前会话设置", "Edit current session settings"),
    (
        "拖放回工作区以重新停靠",
        "Drag back into the workspace to dock again",
    ),
    ("关闭浮窗", "Close floating window"),
    ("停靠", "Dock"),
    ("停靠回主工作区", "Dock back to the workspace"),
    ("文件(F)", "File"),
    (
        "新建 SSH / Telnet / 串口会话…",
        "New SSH / Telnet / Serial session…",
    ),
    ("新建 SSH 隧道连接…", "New SSH tunnel…"),
    ("默认 Shell", "Default shell"),
    ("编辑(E)", "Edit"),
    ("复制选区", "Copy selection"),
    ("查找…", "Find…"),
    ("查看(V)", "View"),
    ("显示 / 隐藏会话", "Show / hide sessions"),
    ("显示 / 隐藏 AI 对话", "Show / hide AI chat"),
    ("显示 / 隐藏 SFTP 文件", "Show / hide SFTP files"),
    ("回到底部", "Scroll to bottom"),
    ("工具(T)", "Tools"),
    ("SFTP 文件传输…", "SFTP file transfer…"),
    ("选项(O)", "Options"),
    ("设置…", "Settings…"),
    ("JumpServer 堡垒机配置…", "JumpServer configuration…"),
    ("组件查看模式", "Panel layout"),
    ("界面栏显示", "Interface bars"),
    ("主机密钥管理器(H)…", "Host key manager…"),
    ("用户密钥管理器(U)…", "User key manager…"),
    ("导入/导出", "Import / export"),
    ("导入 Xshell 会话 (.xts)…", "Import Xshell sessions (.xts)…"),
    ("导入 RShell 会话 (.rsh)…", "Import RShell sessions (.rsh)…"),
    (
        "导出全部 RShell 会话 (.rsh)…",
        "Export all RShell sessions (.rsh)…",
    ),
    ("导出全部给 Xshell (.xts)…", "Export all for Xshell (.xts)…"),
    ("MCP 设置…", "MCP settings…"),
    ("最近连接", "Recent connections"),
    ("暂无最近连接", "No recent connections"),
    ("窗口(W)", "Window"),
    ("单终端（合并分屏）", "Single terminal (merge panes)"),
    ("左右分屏", "Side-by-side panes"),
    ("上下分屏", "Stacked panes"),
    ("网格分屏", "Grid panes"),
    ("帮助(H)", "Help"),
    ("关于与更新…", "About & Updates…"),
    ("分屏", "Split"),
    ("合并终端分屏", "Merge terminal panes"),
    ("会话", "Sessions"),
    ("最小化", "Minimize"),
    ("还原", "Restore"),
    ("最大化", "Maximize"),
    ("快捷管理", "Shortcuts"),
    ("管理快捷栏", "Manage shortcut bar"),
    (
        "拖入会话或点「快捷管理」固定到快捷栏",
        "Drag a session here or click Shortcuts to pin it",
    ),
    ("从快捷栏移除", "Remove from shortcut bar"),
    ("快捷栏向左翻页", "Scroll shortcut bar left"),
    ("快捷栏向右翻页", "Scroll shortcut bar right"),
    (
        "就绪 · 配置保存在本机",
        "Ready · settings are stored locally",
    ),
    ("正在处理会话文件…", "Processing session file…"),
    (
        "右键可隐藏或恢复界面栏",
        "Right-click to hide or restore interface bars",
    ),
    // dock_layout
    ("SFTP 文件", "SFTP files"),
    ("AI 对话", "AI chat"),
    ("三组件", "Three panels"),
    ("左右", "Left / right"),
    ("靠右", "Right dock"),
    ("专注", "Focus"),
    ("停靠到最左侧", "Dock to far left"),
    ("停靠到最右侧", "Dock to far right"),
    ("停靠到顶部", "Dock to top"),
    ("停靠到底部", "Dock to bottom"),
    ("左侧分屏", "Split left"),
    ("右侧分屏", "Split right"),
    ("上方堆叠", "Stack above"),
    ("下方堆叠", "Stack below"),
    ("合并为标签页", "Merge as tab"),
    ("左侧边缘", "left edge"),
    ("右侧边缘", "right edge"),
    (
        "拖动可调整标签顺序、合并或分屏",
        "Drag to reorder tabs, merge, or split",
    ),
    // chrome & menus
    ("菜单栏", "Menu bar"),
    ("工具栏", "Toolbar"),
    ("快捷栏", "Shortcut bar"),
    ("窗口控制", "Window controls"),
    ("显示全部栏", "Show all bars"),
    (
        "隐藏后可右键底部状态栏恢复；Ctrl+Shift+M 切换菜单栏。",
        "Right-click the status bar to restore; Ctrl+Shift+M toggles the menu bar.",
    ),
    ("显示 / 隐藏", "Show / hide "),
    ("新建子文件夹", "New subfolder"),
    ("重命名 / 移动文件夹", "Rename / move folder"),
    ("删除空文件夹", "Delete empty folder"),
    (
        "请先移动会话和子文件夹",
        "Move sessions and subfolders out first",
    ),
    ("添加到快捷栏", "Pin to shortcut bar"),
    ("编辑会话", "Edit session"),
    ("导出全部会话 (.rsh)…", "Export all sessions (.rsh)…"),
    ("移动到文件夹", "Move to folder"),
    ("删除会话配置", "Delete session"),
    (
        "拖动上/下边缘排序；拖到文件夹中部移入",
        "Drag to top/bottom edge to reorder; drop onto center of a folder to move into it",
    ),
    // Shortcut manager & session info
    ("会话信息", "Session info"),
    ("协议", "Protocol"),
    ("串口", "Serial"),
    ("连接地址", "Endpoint"),
    ("所在文件夹", "Folder"),
    (
        "点击「添加会话」把常用服务器固定到快捷栏",
        "Click \"Add session\" to pin frequently used servers to the shortcut bar",
    ),
    ("＋ 添加会话", "+ Add session"),
    (
        "没有可添加的已保存会话",
        "No unpinned saved sessions available",
    ),
    ("快捷栏为空", "Shortcut bar is empty"),
    ("↑ 上移", "↑ Move up"),
    ("↓ 下移", "↓ Move down"),
    // Terminal view (find & context menu & paste)
    ("关闭查找", "Close"),
    ("查找终端历史", "Find in terminal history"),
    ("未找到", "Not found"),
    ("添加选中内容到 AI 对话", "Send selection to AI chat"),
    ("确认多行粘贴", "Confirm multiline paste"),
    (
        "多行文本可能立即执行命令。请确认目标连接和内容。",
        "Multiline text may execute commands immediately. Verify the target and content.",
    ),
    // Status & shells
    ("内置Terminal", "Built-in Terminal"),
    (
        "RShell 内置 Shell（rubash）",
        "RShell Built-in Shell (rubash)",
    ),
    ("RShell 内置 Shell", "RShell Built-in Shell"),
    ("本地 PowerShell", "Local PowerShell"),
    ("已连接", "Connected"),
    ("已连接 · Telnet 明文", "Connected · Telnet (plaintext)"),
    ("已连接 · 仅隧道", "Connected · Tunnel only"),
    (
        "已断开 · 按回车进入默认 Shell",
        "Disconnected · Press Enter for default shell",
    ),
    (
        "正在保存首次连接的主机密钥…",
        "Saving host key for first connection…",
    ),
    ("正在保存主机密钥…", "Saving host key…"),
    (
        "等待 SSH 交互式认证",
        "Waiting for SSH interactive authentication",
    ),
    (
        "等待选择 ZMODEM 文件 / 目录",
        "Waiting for ZMODEM file/folder selection",
    ),
    (
        "JumpServer 会话暂未启用 ZMODEM 传输",
        "ZMODEM transfer is not enabled for JumpServer sessions yet",
    ),
    // Session confirmations, delete, folder, import/export, auth
    ("退出 RShell？", "Exit RShell?"),
    (
        "正在运行的会话将断开连接。",
        "Running sessions will be disconnected.",
    ),
    ("断开并退出", "Disconnect & exit"),
    ("终止会话？", "Close session?"),
    (
        "选中的连接将断开。",
        "Selected connections will be disconnected.",
    ),
    ("断开并关闭", "Disconnect & close"),
    ("断开连接？", "Disconnect?"),
    ("删除保存的会话？", "Delete saved session?"),
    (
        "正在运行的连接将保留，主机指纹不会删除。",
        "Active connections stay open and trusted host keys are not removed.",
    ),
    ("文件夹设置", "Folder settings"),
    ("文件夹名称", "Folder name"),
    ("父文件夹", "Parent folder"),
    (
        "连接已取消 · 按回车重新连接",
        "Connection canceled · Press Enter to reconnect",
    ),
    ("按回车重新连接", "Press Enter to reconnect"),
    ("SSH 交互式认证", "SSH interactive authentication"),
    (
        "认证未通过，请重新验证。",
        "Authentication failed. Please try again.",
    ),
    ("取消连接", "Cancel connection"),
    (
        "默认使用身份验证器（OTP），输入 6 位数字后自动验证。",
        "Authenticator (OTP) is selected by default. The code is submitted automatically after 6 digits.",
    ),
    (
        "选择邮件验证后将向绑定邮箱发送验证码，点击「发送邮件验证码」后请前往邮箱查收邮件。",
        "A verification code will be sent to your email. Click \"Send email code\" and check your inbox.",
    ),
    (
        "选择短信验证后将向绑定手机发送验证码，点击「发送短信验证码」后请注意查收短信。",
        "A verification code will be sent to your phone. Click \"Send SMS code\" and check your messages.",
    ),
    (
        "选择该验证方式后，请按服务端下一步提示完成二次验证。",
        "After selecting this method, follow the next prompt from the server to finish MFA.",
    ),
    (
        "请输入验证器 App 中的动态验证码，输满 6 位数字后自动验证。",
        "Enter the code from your authenticator app. It is submitted automatically after 6 digits.",
    ),
    (
        "验证码已发送，请前往绑定邮箱查收邮件，并在下方输入邮件验证码。",
        "Verification code sent. Check your email inbox and enter the code below.",
    ),
    (
        "验证码已发送，请查收手机短信，并在下方输入短信验证码。",
        "Verification code sent. Check your SMS messages and enter the code below.",
    ),
    (
        "请输入对应的二次验证码。",
        "Enter the corresponding verification code.",
    ),
    ("输入动态验证码", "Enter OTP code"),
    ("输入邮件验证码", "Enter email code"),
    ("输入短信验证码", "Enter SMS code"),
    ("发送邮件验证码", "Send email code"),
    ("发送短信验证码", "Send SMS code"),
    ("下一步", "Next"),
    ("正在等待服务器响应…", "Waiting for server response…"),
    (
        "等待服务器确认 SSH 认证",
        "Waiting for SSH authentication confirmation",
    ),
    (
        "SSH 认证已通过，正在打开终端",
        "SSH authenticated, opening terminal",
    ),
    ("设置导出主密码", "Set export master password"),
    (
        "导出文件包含目录、会话配置和已保存的 SSH 密码。导入时需要此主密码。",
        "The export file contains folders, session configs and saved SSH passwords. This master password is required to import.",
    ),
    (
        "至少 8 个字符，最多 1024 字节。",
        "At least 8 characters, up to 1024 bytes.",
    ),
    ("输入导出时设置的主密码", "Enter the export master password"),
    ("主密码", "Master password"),
    ("再次输入主密码", "Re-enter master password"),
    ("两次输入的主密码不同", "Master passwords do not match"),
    ("导入 Xshell 会话", "Import Xshell sessions"),
    (
        "导入 SSH / Telnet 配置与文件夹；新建独立导入目录，不覆盖现有会话。",
        "Imports SSH/Telnet profiles and folders into a new folder without overwriting existing sessions.",
    ),
    (
        "不导入密码、私钥、脚本、代理、转发或主机信任。SSH 缺少用户名时需补填。Telnet 使用明文传输，登录信息在终端输入。",
        "Passwords, private keys, scripts, proxies, tunnels, and host trust are not imported. Missing SSH usernames must be filled in. Telnet is plaintext; enter credentials in the terminal.",
    ),
    (
        "串口枚举参数尚不兼容，将跳过并计数。仅支持 UTF-8 / UTF-16 会话。",
        "Serial enum options are not compatible yet and will be skipped and counted. Only UTF-8 / UTF-16 sessions are supported.",
    ),
    (
        "文件名支持 UTF-8 / GBK。已有中文乱码：选择原 XTS 后点「修复已导入名称」，无需重复导入。",
        "Filenames support UTF-8 / GBK. To fix garbled names already imported, pick the original .xts file and click \"Repair imported names\".",
    ),
    (
        "Xshell 导出的 .xts 文件路径",
        "Path to Xshell .xts export file",
    ),
    ("选择 Xshell 导出文件", "Select Xshell export file"),
    ("Xshell 导出", "Xshell export"),
    ("导入配置和文件夹", "Import sessions and folders"),
    (
        "修复已导入名称（不新增会话）",
        "Repair imported names (no duplicates)",
    ),
    ("正在后台导入并保存…", "Importing and saving in background…"),
    // Session editor & serial & tunnel
    ("会话设置", "Session settings"),
    (
        "正在后台读取 RShell 加密凭据…",
        "Reading encrypted credentials in background…",
    ),
    ("连接方式", "Protocol"),
    ("连接成功后自动执行命令", "Run a command after connecting"),
    ("Shell 空闲超时", "Shell idle timeout"),
    ("SSH Shell 默认空闲超时", "Default SSH shell idle timeout"),
    (
        "仅在开启登录命令且内容为空时填入，不修改已保存的命令。",
        "Fills an empty login command when enabled. Saved commands are unchanged.",
    ),
    ("8 小时", "8 hours"),
    ("24 小时", "24 hours"),
    ("3 天", "3 days"),
    ("7 天", "7 days"),
    (
        "每次打开 SSH Shell 时发送一次。命令以明文保存，请勿填写密码或令牌。",
        "Sent once per SSH shell. Stored in plain text. Do not enter passwords or tokens.",
    ),
    ("SSH 隧道", "SSH tunnels"),
    ("Telnet（明文）", "Telnet (plaintext)"),
    ("串口 (Serial)", "Serial"),
    ("连接设置", "Connection settings"),
    (
        "选择 SSH、Telnet 或串口，连接后将在新标签打开。",
        "Choose SSH, Telnet, or Serial; connects in a new tab.",
    ),
    ("文件夹", "Folder"),
    ("主机 / IP", "Host / IP"),
    ("端口", "Port"),
    ("用户名", "Username"),
    ("登录说明", "Login note"),
    (
        "Telnet 不加密；用户名仅作备注，账号和密码请在终端手动输入。",
        "Telnet is unencrypted; username is a note only. Enter credentials directly in the terminal.",
    ),
    ("认证", "Authentication"),
    ("密码", "Password"),
    ("私钥", "Private key"),
    ("用户密钥", "User key"),
    (
        "选择已生成 / 导入的密钥",
        "Select a generated / imported key",
    ),
    (
        "暂无密钥，请先在用户密钥管理器生成或导入",
        "No keys yet. Generate or import one in User Key Manager.",
    ),
    (
        "该托管密钥已设置密码，连接时需填写私钥口令（可勾选下方记住）",
        "This managed key has a passphrase; enter it to connect (or check Remember below).",
    ),
    (
        "该托管密钥未设置密码，私钥口令可留空",
        "This managed key has no passphrase; leave blank.",
    ),
    (
        "托管密钥与外部私钥均支持口令保护；未加密的私钥口令可留空",
        "Both managed and external private keys support passphrases; leave blank if unencrypted.",
    ),
    ("正在加载用户密钥…", "Loading user keys…"),
    ("私钥路径", "Private key path"),
    ("选择私钥文件", "Select private key file"),
    ("选择 SSH 私钥", "Select SSH private key"),
    ("私钥口令", "Key passphrase"),
    ("输入登录密码", "Enter login password"),
    ("请输入私钥口令", "Enter private key passphrase"),
    ("未加密的私钥可留空", "Leave blank if unencrypted"),
    (
        "复制密码或私钥口令到剪贴板",
        "Copy password or key passphrase to clipboard",
    ),
    (
        "记住密码 / 口令，下次连接自动登录",
        "Remember password / passphrase for automatic login",
    ),
    (
        "勾选后按 Enter 或「保存并连接」保存到 RShell 加密文件。",
        "Press Enter or \"Save & connect\" to save encrypted credentials.",
    ),
    (
        "勾选后按 Enter 或「保存并连接」保存到 RShell 加密文件；「仅连接」不保存。",
        "Press Enter or \"Save & connect\" to save encrypted credentials; \"Connect only\" does not save.",
    ),
    ("保存会话", "Save session"),
    ("保存并连接", "Save & connect"),
    ("连接（自动保存）", "Connect (auto-save)"),
    ("仅连接", "Connect only"),
    ("端口号", "Port"),
    ("可用端口", "Available ports"),
    (
        "未发现端口，可手动填写或刷新",
        "No ports found; enter manually or refresh",
    ),
    ("端口检测", "Port scan"),
    ("波特率", "Baud rate"),
    ("常用值", "Presets"),
    ("数据位", "Data bits"),
    ("停止位", "Stop bits"),
    ("奇偶校验", "Parity"),
    ("奇 (Odd)", "Odd"),
    ("偶 (Even)", "Even"),
    ("流控制", "Flow control"),
    ("本地转发", "Local forward"),
    ("远程转发", "Remote forward"),
    ("动态 SOCKS5", "Dynamic SOCKS5"),
    (
        "认证成功后自动启动；任一规则启动失败将关闭本次连接。",
        "Starts automatically after authentication; if any rule fails to start, the connection closes.",
    ),
    (
        "仅建立隧道，不打开远程终端",
        "Tunnel only (no remote shell)",
    ),
    (
        "修改规则后重新连接生效。断开或关闭所属标签会停止全部转发。",
        "Reconnect for rule changes to take effect. Disconnecting or closing the tab stops all forwards.",
    ),
    ("服务端监听", "Remote bind"),
    ("本机监听", "Local bind"),
    ("本机访问目标", "Local target"),
    ("服务端访问目标", "Remote target"),
    (
        "目标地址从 SSH 服务端访问，例如内网数据库的主机和端口。",
        "Target is reached from the SSH server, e.g. an internal database host and port.",
    ),
    (
        "目标地址从本机访问；服务端须允许远程转发，监听范围由其策略决定。",
        "Target is reached from this machine; the SSH server must allow remote forwarding.",
    ),
    (
        "无认证 SOCKS5，仅限回环监听；支持 TCP CONNECT、IPv4 / IPv6 和远端域名解析。",
        "Unauthenticated SOCKS5 on loopback only; supports TCP CONNECT, IPv4/IPv6, and remote DNS.",
    ),
    (
        "非回环监听可能允许其他设备使用此转发，请检查网络访问范围。",
        "Non-loopback bind may expose this forward to other machines. Check your network scope.",
    ),
    ("添加隧道规则", "Add tunnel rule"),
    (
        "添加一条规则，配置监听地址、端口及访问目标。",
        "Add a rule to configure bind address, port, and target.",
    ),
    (
        "此标签为复制的终端渠道；隧道由原始连接标签管理。",
        "This tab is a duplicated channel; tunnels are managed by the original connection tab.",
    ),
    ("隧道连接", "Tunnel connection"),
    ("SSH 隧道状态", "SSH tunnel status"),
    ("已禁用", "Disabled"),
    ("已停止", "Stopped"),
    ("等待连接", "Waiting for connection"),
    (
        "此会话不提供终端输入。使用工具栏断开或重新连接。",
        "This session has no terminal input. Use the toolbar to disconnect or reconnect.",
    ),
    // Key managers & host editor
    ("主机密钥管理器", "Host key manager"),
    ("用户密钥管理器", "User key manager"),
    ("已保存的用户密钥", "Saved user keys"),
    (
        "私钥由当前系统用户加密保护，名称同时用作公钥注释",
        "Private keys are encrypted for the current OS user; the name is also used as the public key comment.",
    ),
    ("新建密钥", "New key"),
    ("名称 / 注释", "Name / Comment"),
    ("名称 / 注释：", "Name / Comment: "),
    ("长度（位）", "Bits"),
    ("口令", "Passphrase"),
    ("口令保护：", "Passphrase: "),
    ("SHA-256 指纹", "SHA-256 Fingerprint"),
    ("已加密", "Encrypted"),
    (
        "暂无用户密钥。点击右上角“新建密钥”生成或导入",
        "No user keys yet. Click \"New key\" in the top right to generate or import one.",
    ),
    ("复制公钥", "Copy public key"),
    ("已复制公钥到剪贴板", "Public key copied to clipboard"),
    ("导出公钥…", "Export public key…"),
    ("导出私钥…", "Export private key…"),
    ("修改密码…", "Change passphrase…"),
    ("设置密码…", "Set passphrase…"),
    ("用于 SSH 会话…", "Use for SSH session…"),
    (
        "选择后在会话属性中检查并保存；如密钥已设密码，请填写私钥口令。",
        "Review and save in session settings; enter the passphrase if the key is encrypted.",
    ),
    (
        "已设置密码（使用时需输入口令）",
        "Protected (passphrase required)",
    ),
    ("未设置", "Not set"),
    ("删除用户密钥？", "Delete user key?"),
    (
        "删除后无法恢复。引用此密钥的会话在下次认证时将无法使用。",
        "This cannot be undone. Sessions referencing this key will fail to authenticate.",
    ),
    ("删除密钥", "Delete key"),
    ("新建用户密钥", "New user key"),
    ("生成新密钥", "Generate new key"),
    ("导入私钥", "Import private key"),
    ("例如：work-ed25519", "e.g. work-ed25519"),
    ("密钥类型", "Key type"),
    ("密钥密码", "Key passphrase"),
    (
        "可选：留空表示不设置密码",
        "Optional: leave blank for no passphrase",
    ),
    ("确认密码", "Confirm passphrase"),
    ("再次输入密钥密码", "Re-enter key passphrase"),
    ("两次输入的密码不一致", "Passphrases do not match"),
    (
        "生成后私钥将由当前系统用户加密保存；如设置了密钥密码，使用时还需输入该口令。",
        "The generated private key is encrypted for the current OS user; if a passphrase is set, it is required when using the key.",
    ),
    ("例如：prod-bastion", "e.g. prod-bastion"),
    ("无口令可留空", "Leave blank if none"),
    (
        "导入后保留该口令（使用该密钥时需输入口令）",
        "Keep this passphrase after import (required when using the key)",
    ),
    (
        "支持 OpenSSH / PEM 格式私钥，导入后将由当前系统用户加密保存。",
        "Supports OpenSSH / PEM private keys; stored encrypted for the current OS user.",
    ),
    ("选择文件并导入…", "Choose file & import…"),
    ("修改密钥密码", "Change key passphrase"),
    ("设置密钥密码", "Set key passphrase"),
    ("当前密码", "Current passphrase"),
    (
        "必填：输入当前密钥密码",
        "Required: enter current passphrase",
    ),
    ("新密码", "New passphrase"),
    ("留空可移除密钥密码", "Leave blank to remove passphrase"),
    ("输入新的密钥密码", "Enter new passphrase"),
    ("确认新密码", "Confirm new passphrase"),
    ("再次输入新密码", "Re-enter new passphrase"),
    ("两次输入的新密码不一致", "New passphrases do not match"),
    (
        "留空新密码将移除密钥口令，保留当前系统用户加密保护。",
        "Leaving the new passphrase blank removes the key passphrase while keeping OS-user encryption.",
    ),
    (
        "设置后，使用该密钥连接 SSH 或导出私钥时都需要输入该密码。",
        "Once set, this passphrase is required for SSH connections and private key export.",
    ),
    ("导出私钥", "Export private key"),
    ("当前密钥密码", "Current key passphrase"),
    (
        "必填：用于解密当前托管密钥",
        "Required: to decrypt the managed key",
    ),
    ("导出保护口令", "Export passphrase"),
    (
        "必填：用于加密导出的私钥",
        "Required: to encrypt the exported private key",
    ),
    (
        "导出为有口令保护的 OpenSSH 私钥，目标须为不存在的新文件。",
        "Exports as a passphrase-protected OpenSSH private key to a new file.",
    ),
    ("选择位置并导出…", "Choose location & export…"),
    ("已信任的 SSH 主机", "Trusted SSH hosts"),
    (
        "此处管理 RShell 内置 SSH 的信任记录。系统 ssh 使用 OpenSSH 的记录。",
        "Manages trusted hosts for RShell's built-in SSH client. System ssh uses OpenSSH's known_hosts.",
    ),
    ("主机", "Host"),
    ("算法", "Algorithm"),
    ("记录时间", "Trusted"),
    ("操作", "Action"),
    ("尚无已信任的主机", "No trusted hosts yet"),
    ("复制指纹", "Copy fingerprint"),
    ("核验 / 更新 / 移除…", "Verify / Update / Remove…"),
    ("独立核验主机密钥", "Verify host key out-of-band"),
    ("当前信任的指纹", "Currently trusted fingerprint"),
    (
        "从服务器管理员或可信管理渠道取得主机公钥与 SHA-256 指纹后再更新。密钥变化的原连接仍然保持阻断，更新后需重新连接。",
        "Obtain the host public key and SHA-256 fingerprint from your server administrator or a trusted channel before updating. Blocked connections remain blocked until you reconnect.",
    ),
    (
        "主机公钥（OpenSSH 格式）",
        "Host public key (OpenSSH format)",
    ),
    (
        "通过可信渠道核验的指纹",
        "Verified fingerprint from trusted channel",
    ),
    (
        "我已核验此次信任变更",
        "I have verified this host key change",
    ),
    (
        "移除信任记录后，下次连接会记录新密钥。当前连接可以继续使用。",
        "After removing this entry, the next connection will trust the new key. Existing connections stay open.",
    ),
    ("核验并更新", "Verify & update"),
    ("移除信任记录", "Remove trusted host"),
    // Updates & About
    (
        "原生 Rust 终端与 SSH 客户端",
        "Native Rust terminal & SSH client",
    ),
    ("当前版本", "Current version"),
    ("检查更新", "Check for updates"),
    ("重新检查", "Check again"),
    ("最新稳定版本", "Latest stable"),
    (
        "GitHub 发布页面 · gooddayday009/rshell",
        "GitHub Releases · gooddayday009/rshell",
    ),
    (
        "正在检查 GitHub 稳定版本…",
        "Checking latest stable release on GitHub…",
    ),
    ("发现新版本", "New version available"),
    (
        "当前已是最新稳定版本，可重新下载安装包",
        "You are on the latest stable version; you can still re-download the package.",
    ),
    (
        "当前版本高于仓库中的最新稳定版本",
        "Current version is newer than the latest stable release.",
    ),
    (
        "下载完成，SHA-256 校验通过",
        "Download complete, SHA-256 verified",
    ),
    ("已打开下载目录", "Opened download folder"),
    (
        "更新任务意外结束，请重试",
        "Update task ended unexpectedly, please retry",
    ),
    ("下载安装包", "Download installer"),
    ("下载便携 ZIP", "Download portable ZIP"),
    ("安装并重启…", "Install & restart…"),
    (
        "安装将关闭所有 SSH 和本地终端会话，完成后重新打开 RShell。请先保存当前工作。",
        "Installing will close all SSH and local terminal sessions and reopen RShell afterward. Save your work first.",
    ),
    ("确认安装并重启", "Confirm install & restart"),
    ("暂不安装", "Not now"),
    (
        "自动安装请下载 Windows 安装包；便携 ZIP 可自行解压使用。",
        "Download the Windows installer for automatic installation, or extract the portable ZIP manually.",
    ),
    (
        "下载 ZIP 后解压，退出 RShell 并将 RShell.app 拖入应用程序目录。",
        "Extract the ZIP, quit RShell, and drag RShell.app into Applications.",
    ),
    ("打开所在目录", "Open folder"),
    ("取消任务", "Cancel task"),
    (
        "任务已取消，可重新检查或下载",
        "Task cancelled. You can check again or retry downloading.",
    ),
    // SFTP
    ("文件", "File"),
    ("传输（下载）", "Transfer (download)"),
    ("传输（上传）", "Transfer (upload)"),
    (
        "双击打开文件夹 · 右键传输 / 重命名 / 删除 · 拖到另一栏传输",
        "Double-click folders · Right-click to transfer / rename / delete · Drag across panes",
    ),
    ("远程主机", "Remote host"),
    ("本地电脑", "Local computer"),
    ("打开 / 刷新", "Open / Refresh"),
    ("上级目录", "Parent folder"),
    ("桌面", "Desktop"),
    ("下载", "Download"),
    ("上传", "Upload"),
    ("查找当前目录文件名…", "Filter files in current folder…"),
    ("大小 / 类型", "Size / Type"),
    ("没有匹配的文件或文件夹", "No matching files or folders"),
    ("目录为空或尚未加载", "Folder is empty or not loaded yet"),
    ("传输队列", "Transfer queue"),
    ("全部暂停", "Pause all"),
    ("清理已完成", "Clear completed"),
    ("全部", "All"),
    ("进行中", "Active"),
    ("已完成", "Completed"),
    ("失败", "Failed"),
    ("已暂停", "Paused"),
    ("传输中", "Transferring"),
    ("正在暂停", "Pausing"),
    ("等待中", "Queued"),
    ("正在读取目录…", "Loading folder…"),
    ("正在操作…", "Working…"),
    ("目录读取已中断", "Directory listing interrupted"),
    (
        "传输中断，可重试续传",
        "Transfer interrupted; retry to resume",
    ),
    ("请先连接 SSH 会话", "Connect an SSH session first"),
    (
        "队列已达 500 项，请清理已完成任务",
        "Queue is full (500 items); clear completed tasks",
    ),
    ("确认删除", "Confirm delete"),
    ("请输入有效的单个文件名", "Enter a valid single filename"),
    (
        "永久删除，不进入回收站。文件夹及其全部内容将递归删除。此操作无法撤销。",
        "Permanently deletes without Recycle Bin. Folders and all contents are removed recursively. This cannot be undone.",
    ),
    ("保存名称", "Save name"),
    (
        "移除队列记录；保留未完成的临时文件",
        "Remove from queue; incomplete temporary files are kept",
    ),
    (
        "同名文件不覆盖；关闭面板后台继续。续传记录仅保留在当前会话，关闭会话或退出程序后不保留。",
        "Existing files are not overwritten; transfers continue in the background. Resume state is kept for this session only.",
    ),
    (
        "暂无任务。选择文件或文件夹后上传 / 下载，或直接拖动。",
        "No transfers yet. Select files or folders to upload/download, or drag them across.",
    ),
    // AI panel & Agent
    ("当前对话", "Current chat"),
    ("新对话（保留当前历史）", "New chat (keep history)"),
    ("导出当前对话为 Markdown", "Export chat as Markdown"),
    ("返回对话", "Back to chat"),
    ("对话历史", "Chat history"),
    (
        "清空当前对话及草稿，并从历史移除当前对话",
        "Clear current chat and draft, and remove from history",
    ),
    ("还原侧栏", "Restore panel"),
    ("最大化 AI 面板", "Maximize AI panel"),
    ("AI 配置", "AI settings"),
    ("收起 AI 对话", "Hide AI chat"),
    ("暂无历史对话", "No chat history yet"),
    ("终端助手", "Terminal Assistant"),
    (
        "告诉我你想了解什么，我来帮你分析",
        "Tell me what you want to investigate",
    ),
    (
        "选择终端文字后可添加到输入框；命令可复制或确认执行",
        "Select text in the terminal to send here; copy or confirm commands to run",
    ),
    ("生成查看目录的命令", "Generate command to list directory"),
    (
        "生成查看当前目录文件的命令，并说明用途",
        "Generate a command to list files in the current directory and explain what it does",
    ),
    ("代码", "Code"),
    ("复制代码", "Copy code"),
    ("复制回复", "Copy reply"),
    (
        "请先选择已连接的目标终端",
        "Select a connected target terminal first",
    ),
    (
        "点击后检查完整命令和目标，再确认执行",
        "Click to review full command and target before running",
    ),
    ("正在导出…", "Exporting…"),
    ("选择连接", "Select connection"),
    ("不选择连接", "No connection"),
    (
        "输入问题，或从终端右键添加选中内容…\nEnter 发送 · Shift+Enter 换行",
        "Ask a question, or right-click terminal selection to add…\nEnter to send · Shift+Enter for newline",
    ),
    (
        "取消本次请求，保留问题和草稿",
        "Cancel this request and keep your prompt",
    ),
    ("正在读取加密对话历史…", "Loading encrypted chat history…"),
    ("会执行", "Execute"),
    ("命令建议", "Commands"),
    ("通用问答", "General Q&A"),
    ("会执行（谨慎选择）", "Execute (use with caution)"),
    (
        "通用问答和命令建议不调用执行工具；代码块可手动确认执行。\n会执行：Agent 调用工具，每条命令仍需确认。",
        "General Q&A and Commands never call execution tools; code blocks require manual confirmation.\nExecute: Agent can invoke tools, with confirmation for every command.",
    ),
    (
        "直接问答，不自动附带终端上下文。",
        "Direct Q&A without attaching terminal context automatically.",
    ),
    ("当前窗口信息", "Terminal context"),
    (
        "发送范围：对话历史、目标身份，以及开启时的所选终端当前视口（最多 6000 字符）。敏感行尽力遮盖，不读取文件。",
        "Included: chat history, target identity, and the selected terminal viewport when enabled (up to 6000 chars). Sensitive lines are best-effort redacted; no files are read.",
    ),
    ("预览终端发送内容", "Preview terminal context"),
    ("终端上下文预览", "Terminal context preview"),
    (
        "遮盖无法识别所有敏感内容；不适合发送时请关闭上下文。",
        "Redaction cannot catch every secret; disable context if the terminal contains sensitive data.",
    ),
    ("选择模型", "Select model"),
    (
        "会执行模式需要 Anthropic Messages 接口；此配置可用于通用问答与命令建议",
        "Execute mode requires Anthropic Messages API; this profile works for Q&A and Commands.",
    ),
    (
        "在 AI 设置中添加或编辑模型；选择后地址、密钥和模型一起生效。会执行模式需要 Anthropic 接口。",
        "Add or edit models in AI settings; endpoint, key, and model switch together. Execute mode requires Anthropic API.",
    ),
    (
        "请在 AI 设置中添加 Anthropic 模型配置",
        "Add an Anthropic model profile in AI settings",
    ),
    ("检查并执行 AI 命令", "Review and run AI command"),
    (
        "目标终端已切换或断开，待执行命令已取消",
        "Target terminal changed or disconnected; pending command cancelled.",
    ),
    (
        "可先修改命令。确认后将向此终端输入命令并按回车，请先检查提示符为空且目标正确。",
        "You can edit the command first. Confirming writes it to this terminal and presses Enter — check that the prompt is empty and the target is right.",
    ),
    ("确认执行", "Run command"),
    ("选择 Agent 组件", "Select Agent component"),
    (
        "此电脑尚未配置可用组件。请选择下载或使用本机已有组件；取消不影响终端和普通对话。",
        "No Agent component is configured on this machine. Download it or select an existing local binary; cancelling does not affect terminals or normal chat.",
    ),
    (
        "已有组件请选择 rshell-agent-sdk.exe，程序将记住路径；不要选择普通 Claude CLI。",
        "Select rshell-agent-sdk.exe (the path will be remembered); do not select regular Claude CLI.",
    ),
    ("下载并使用", "Download & use"),
    ("选择本机组件…", "Select local binary…"),
    ("检查输出并继续 Agent", "Review output & continue Agent"),
    ("Agent · 确认本次命令", "Agent · Confirm command"),
    (
        "命令已发送；等待终端完成后刷新并检查输出。视口可能包含旧内容，不代表退出码。以下内容会发给模型，可先删改。",
        "Command sent. Wait for completion, refresh, and inspect the output. The viewport may contain older text and does not guarantee exit status. Edit before submitting to the model.",
    ),
    ("刷新当前终端视口", "Refresh terminal viewport"),
    ("提交以上输出并继续", "Submit output & continue"),
    (
        "确认前请核对目标、完整命令及终端提示符。确认仅授权本次发送，不授权后续命令。",
        "Verify the target, full command, and prompt before confirming. Approval applies to this single command only.",
    ),
    ("确认执行本次命令", "Confirm & run command"),
    ("停止 Agent", "Stop Agent"),
    (
        "停止 Agent 不会撤回或中断已发送的终端命令。",
        "Stopping the Agent does not undo or interrupt commands already sent to the terminal.",
    ),
    (
        "命令为空、过长或含控制字符",
        "Command is empty, too long, or contains control characters",
    ),
    (
        "命中内置高危命令黑名单",
        "Blocked by built-in high-risk command denylist",
    ),
    (
        "命中内置高危操作黑名单",
        "Blocked by built-in high-risk operation denylist",
    ),
    ("命中自定义命令黑名单", "Blocked by custom command denylist"),
    (
        "请先在 AI 设置中添加并选择默认配置",
        "Add and select a default profile in AI settings first",
    ),
    (
        "请先在 AI 设置中添加并选择 Anthropic 接口模型配置",
        "Add and select an Anthropic profile in AI settings first",
    ),
    (
        "Agent 需要选择已连接的本地 Shell 或 SSH 终端",
        "Agent requires a connected local shell or SSH terminal",
    ),
    (
        "正在读取所选模型的加密凭据…",
        "Reading encrypted credentials for the selected model…",
    ),
    (
        "正在检查 Agent 组件；缺少时将询问下载或选择本机组件。",
        "Checking Agent component; you will be prompted if missing.",
    ),
    (
        "请先在输入框中选择已连接的目标终端",
        "Select a connected target terminal in the composer first",
    ),
    (
        "Agent 运行中，请使用当前命令确认窗口或先停止 Agent",
        "Agent is running; use the active confirmation dialog or stop the Agent first",
    ),
    ("AI 请求意外中断", "AI request interrupted unexpectedly"),
    ("导出任务意外中断", "Export task interrupted unexpectedly"),
    // Settings: Appearance, Sessions, Connection, Shortcuts, AI, MCP
    ("外观与终端", "Appearance & Terminal"),
    (
        "调整当前窗口的界面外观与全部终端标签的显示方式。修改后自动保存。",
        "Customize the window appearance and how all terminal tabs render. Saved automatically.",
    ),
    ("连接与保活", "Connection & Keepalive"),
    ("快捷键", "Shortcuts"),
    ("界面语言", "Interface language"),
    ("简体中文", "简体中文"),
    (
        "切换后立即生效；未收录翻译的文字保持简体中文。",
        "Applies immediately.",
    ),
    ("界面显示", "Interface"),
    ("配色主题", "Color theme"),
    ("RShell 默认", "RShell Default"),
    ("洁白", "Pearl"),
    ("雾灰", "Mist"),
    ("钛灰", "Graphite"),
    ("钴蓝", "Cobalt"),
    ("青绿", "Sage"),
    ("暖黄", "Amber"),
    ("樱粉", "Blush"),
    ("自定义", "Custom"),
    ("背景", "Background"),
    ("文字", "Foreground"),
    ("强调色", "Accent"),
    ("边框", "Border"),
    ("侧栏", "Sidebar"),
    ("界面字体", "UI font"),
    ("系统中文字体", "System CJK font"),
    ("界面字号", "UI font size"),
    ("界面缩放", "UI zoom"),
    (
        "缩放作用于整个窗口，也会放大终端；终端字号可在下方单独调整。系统字体不可用时回退 Geist。",
        "Zoom scales the whole window including terminals; adjust terminal font size separately below. Falls back to Geist if system font is unavailable.",
    ),
    ("终端显示", "Terminal"),
    ("字体", "Font"),
    ("主题", "Theme"),
    (
        "未安装的字体不可选；已有配置在字体缺失时回退 Geist Mono。中文使用系统字体回退。",
        "Uninstalled fonts cannot be selected and fall back to Geist Mono. CJK glyphs fall back to system fonts.",
    ),
    ("终端字号", "Terminal font size"),
    (
        "启用文字抗锯齿（DirectWrite / LCD 次像素）",
        "Enable text antialiasing (DirectWrite / LCD subpixel)",
    ),
    (
        "默认开启。使用 Windows DirectWrite / LCD 次像素渲染提升清晰度；关闭后回退为常规渲染。",
        "Enabled by default. Uses Windows DirectWrite / LCD subpixel rendering for sharper text; disable to fall back to standard rendering.",
    ),
    ("深色界面", "Dark mode"),
    ("浅色界面", "Light mode"),
    ("终端配色预览", "Terminal color preview"),
    (
        "主题影响默认色和 ANSI 16 色；应用界面明暗单独设置，远端真彩色保持原样。",
        "Affects default colors and ANSI 16 palette; app light/dark mode is independent, and remote truecolor stays unchanged.",
    ),
    ("复制与粘贴", "Copy & Paste"),
    (
        "选定文本后自动复制到剪贴板",
        "Copy selected text to clipboard automatically",
    ),
    (
        "粘贴时自动删除尾部换行和空白",
        "Trim trailing newlines and whitespace when pasting",
    ),
    (
        "清理后仍包含多行的内容，需要确认后粘贴。",
        "Multiline content still requires confirmation before pasting.",
    ),
    ("配置与使用说明", "Configuration & Tips"),
    ("配置文件", "Config file"),
    ("终端回看上限", "Scrollback limit"),
    (
        "范围 0–100000 行，0 表示不保留回看。应用到全部终端并保存；降低上限会丢弃超出的旧历史。行数越多，内存占用越大。",
        "Range 0–100000 lines (0 disables scrollback). Applies to all terminals; lowering discards excess history. More lines use more memory.",
    ),
    (
        "Shift + 鼠标可强制选择文本。",
        "Hold Shift while dragging to force text selection.",
    ),
    // Settings: Shortcuts
    (
        "点击键位后按新组合键。需要 Ctrl 或 Alt；Esc 取消录入。修改后自动保存。",
        "Click a binding and press a new key combo (Ctrl or Alt required; Esc cancels). Saved automatically.",
    ),
    ("新建默认 Shell", "New default shell"),
    ("上一个标签", "Previous tab"),
    ("下一个标签", "Next tab"),
    ("上一个标签（备用）", "Previous tab (alt)"),
    ("下一个标签（备用）", "Next tab (alt)"),
    ("复制终端选区", "Copy terminal selection"),
    ("查找终端内容", "Find in terminal"),
    ("会话搜索", "Search sessions"),
    ("请按快捷键…", "Press shortcut…"),
    ("恢复默认快捷键", "Restore default shortcuts"),
    (
        "Ctrl+C、Ctrl+V、Ctrl+X 已由终端输入和剪贴板保留",
        "Ctrl+C, Ctrl+V, and Ctrl+X are reserved for terminal input and clipboard.",
    ),
    (
        "快捷键重复，或使用了 Enter、Tab 等保留按键",
        "Duplicate shortcut or reserved key (such as Enter or Tab).",
    ),
    // Settings: Sessions
    ("启用命令行（CLI）", "Enable command-line interface (CLI)"),
    (
        "默认关闭，旧配置也保持关闭。开启后可从 rshell-cli 执行远端命令和 SFTP 同步，并读取已保存的会话凭据。关闭仅阻止新调用，不中止已运行的任务。此开关不是同一系统用户下的安全隔离边界。",
        "Disabled by default. When enabled, rshell-cli can run remote commands and SFTP sync using saved session credentials. Turning it off only blocks new calls. Not a security boundary within the same OS user.",
    ),
    (
        "启用后可使用已保存的会话凭据；不开放网络监听端口。",
        "Uses saved session credentials locally; opens no network listening port.",
    ),
    ("AI 工具 Skill（rshell-cli）", "AI Tool Skill (rshell-cli)"),
    (
        "将内置的 rshell-cli Skill（SKILL.md、references/cli-reference.md、README.md）一键写入所选本机 AI 工具的 skills 目录。仅覆盖这 3 个文件，不影响目录中其他文件，也不会自动修改上方的 CLI 启用开关。",
        "Write the built-in rshell-cli skill (SKILL.md, references/cli-reference.md, README.md) to the selected local AI tool skill directories. Only updates these 3 files without touching other files or changing the CLI toggle above.",
    ),
    ("通用 (~/.agents)", "Shared (~/.agents)"),
    ("一键应用 Skill 到本机", "Apply Skill Locally"),
    ("正在应用 Skill…", "Applying Skill…"),
    (
        "请至少选择一个目标 AI 工具目录",
        "Select at least one target AI tool directory",
    ),
    (
        "无法定位当前用户主目录",
        "Unable to locate current user home directory",
    ),
    (
        "后台安装任务意外中断",
        "Background skill installation interrupted",
    ),
    (
        "在单一 RShell 窗口中打开多个会话",
        "Open multiple sessions in a single RShell window",
    ),
    (
        "当前版本通过同一窗口的标签页管理多个会话。",
        "This version manages multiple sessions using tabs in one window.",
    ),
    (
        "用于启动页、新建标签和断开后回车。内置 rubash 不依赖 Git；Git Bash 需要本机安装。",
        "Used for startup, new tabs, and pressing Enter after disconnect. Built-in rubash needs no Git; Git Bash must be installed locally.",
    ),
    (
        "程序路径：随 RShell 提供，无需配置",
        "Executable path: bundled with RShell, no setup required",
    ),
    ("程序路径", "Executable path"),
    (
        "未检测到，可填写程序绝对路径",
        "Not detected; enter absolute executable path",
    ),
    ("保存路径", "Save path"),
    ("自动检测", "Auto-detect"),
    (
        "退出 RShell 时确认断开连接",
        "Confirm before disconnecting when exiting RShell",
    ),
    (
        "会话终止时确认断开连接",
        "Confirm before disconnecting when closing a session",
    ),
    (
        "清除滚动缓冲区，当连接关闭",
        "Clear scrollback buffer when connection closes",
    ),
    (
        "自动将更改保存到当前会话文件",
        "Automatically save changes to the current session profile",
    ),
    (
        "自动保存适用于已保存会话的“连接”操作；凭据变更仍需显式保存。",
        "Applies when connecting a saved session; credential changes still require explicit saving.",
    ),
    (
        "新建 SSH 会话默认记住密码 / 口令",
        "Remember password / passphrase by default for new SSH sessions",
    ),
    (
        "只影响之后新建的 SSH 会话；保存会话时仍可单独取消勾选。",
        "Affects newly created SSH sessions only; you can still uncheck it per session.",
    ),
    // Settings: Connection & Keepalive
    ("保持活动状态", "Keepalive"),
    (
        "SSH 会话默认使用全局设置，保存后在下次连接时生效。",
        "SSH sessions inherit global defaults; changes apply on the next connection.",
    ),
    ("全局默认", "Global default"),
    ("使用全局默认", "Use global default"),
    (
        "连接会话期间发送保持活动状态消息",
        "Send SSH keepalive packets while connected",
    ),
    ("网络空闲时发送字符串", "Send string when idle"),
    (
        "按 UTF-8 原样发送到远端终端，内容会明文保存，请勿填写秘密。",
        "Sent verbatim as UTF-8 and stored in plaintext — do not enter secrets.",
    ),
    ("启用 TCP 保持活动", "Enable TCP keepalive"),
    (
        "TCP 探测使用系统默认时间。",
        "TCP probes use OS default intervals.",
    ),
    ("保存保活设置", "Save keepalive settings"),
    // Settings: AI
    (
        "搜索 AI 设置或模型配置…",
        "Search AI settings or model profiles…",
    ),
    ("Agent 设置", "Agent settings"),
    (
        "使用会执行 Agent 时，缺少组件会弹出选择框，可下载或选择本机组件；普通对话无需组件。每条命令仍须人工确认。",
        "In Execute mode, RShell prompts to download or select the Agent component if missing; normal chat needs no extra component. Every command still requires confirmation.",
    ),
    (
        "SDK 组件路径（留空使用缓存或弹出选择框）",
        "SDK binary path (leave blank to use cache or prompt)",
    ),
    (
        "模型、API 地址和密钥统一使用下方模型配置；会执行模式需要 Anthropic Messages 接口。",
        "Uses the active model profile below for endpoint, key, and model. Execute mode requires Anthropic Messages API.",
    ),
    ("最大轮次", "Max turns"),
    ("保存 Agent 配置", "Save Agent settings"),
    ("AI 配置列表", "AI model profiles"),
    ("＋ 新增配置", "+ Add profile"),
    (
        "尚无模型配置，添加 OpenAI 或 Anthropic 接口后即可开始对话；会执行模式需要 Anthropic 接口。",
        "No model profiles yet. Add an OpenAI or Anthropic profile to start chatting; Execute mode requires Anthropic.",
    ),
    ("设为默认", "Set default"),
    ("OpenAI 兼容", "OpenAI Compatible"),
    ("AI 命令黑名单", "AI command denylist"),
    (
        "内置高危规则始终生效。此处可额外禁止命令名，每行一个；只匹配命令的第一个单词，不区分大小写。",
        "Built-in high-risk rules always apply. Add extra blocked command names here (one per line; matches first word, case-insensitive).",
    ),
    ("例如：curl", "e.g. curl"),
    ("保存黑名单", "Save denylist"),
    ("AI 对话字体", "AI chat font"),
    (
        "单独设置 AI 消息和输入框的字体，不影响终端或全局界面。",
        "Applies only to AI messages and composer; does not affect terminals or UI.",
    ),
    ("等宽字体", "Monospace"),
    ("跟随界面字体", "Follow UI font"),
    ("AI 对话字号", "AI chat font size"),
    ("10–24 · 默认 12", "10–24 · Default 12"),
    ("没有匹配的 AI 设置", "No matching AI settings"),
    ("正在保存 AI 配置…", "Saving AI configuration…"),
    ("编辑 AI 配置", "Edit AI profile"),
    ("接口类型", "API format"),
    ("配置名称", "Profile name"),
    ("API 基础地址", "API base URL"),
    ("模型名称", "Model name"),
    ("留空保留已保存的密钥", "Leave blank to keep saved key"),
    (
        "加密保存 API Key（当前系统用户）",
        "Save API key encrypted (current OS user)",
    ),
    (
        "取消勾选并保存会删除原密钥；密钥不写入配置 JSON。",
        "Unchecking and saving removes the stored key; keys are never written to config JSON.",
    ),
    (
        "填写服务商对应协议的基础地址与模型 ID。Anthropic 地址可带 /v1；选择接口类型不会自动转换服务商协议。会执行模式只支持 Anthropic 格式。",
        "Enter the base URL and model ID for your provider's protocol. Anthropic URLs may include /v1; Execute mode supports Anthropic format only.",
    ),
    (
        "HTTP 不加密传输，仅建议用于可信本机服务。",
        "HTTP is unencrypted; recommended for trusted local services only.",
    ),
    ("删除 AI 配置", "Delete AI profile"),
    ("此配置", "this profile"),
    // Settings: MCP & confirmation
    ("确认 MCP 命令", "Confirm MCP command"),
    ("目标终端", "Target terminal"),
    ("来源", "Source"),
    ("本次命令", "Command"),
    ("用途", "Purpose"),
    ("影响", "Impact"),
    ("前提", "Prerequisites"),
    (
        "我已核对目标、命令和终端提示符，当前输入行为空",
        "I have verified the target, command, and that the terminal prompt is empty",
    ),
    ("发送本次命令", "Send command"),
    ("MCP 服务", "MCP Service"),
    (
        "外部 AI 客户端通过本机 stdio 接入，由 RShell 管理终端授权。",
        "External AI clients connect via local stdio; RShell manages terminal authorization.",
    ),
    ("正在读取配置与历史", "Loading configuration and history…"),
    ("接入方式", "Connections"),
    ("能力", "Capabilities"),
    ("权限管理", "Permissions"),
    ("命令规则", "Command rules"),
    ("历史命令", "Audit history"),
    ("正在保存", "Saving…"),
    ("保存配置", "Save settings"),
    (
        "保存后生效，客户端需重新连接",
        "Applies after saving; clients must reconnect.",
    ),
    ("读取终端视口", "Read terminal viewport"),
    (
        "读取已绑定标签的可见内容，最多 8 KiB。内容在返回客户端前脱敏。",
        "Reads visible text from the bound tab (up to 8 KiB), redacted before returning.",
    ),
    ("提交命令建议", "Submit command"),
    (
        "命令通过规则检查后提交。默认需要逐条确认，关闭审批后可直接发送。",
        "Submits commands after rule checks. Requires per-command approval by default, or sends directly when approval is disabled.",
    ),
    ("本机接入", "Local transport"),
    ("启用本地 MCP 服务", "Enable local MCP service"),
    ("命令需要逐条审批", "Require approval for each command"),
    (
        "开启时每条命令都显示确认窗口。关闭后，已授权且已绑定会话的 MCP 命令直接提交，调用仍写入审计历史。",
        "When enabled, every command opens a confirmation modal. When disabled, authorized and bound MCP commands submit directly and are still logged to audit history.",
    ),
    (
        "已授权并绑定的命令会直接写入终端并回车，调用仍写入审计历史。",
        "Authorized bound commands are written to the terminal with Enter immediately and recorded in audit history.",
    ),
    (
        "启动 RShell 后，将连接配置添加到 MCP 客户端。",
        "Start RShell, then add the connection config to your MCP client.",
    ),
    ("客户端连接", "Client connections"),
    ("新建连接", "New connection"),
    (
        "暂无连接。新建后可绑定终端并复制客户端配置。",
        "No connections yet. Create one to bind a terminal and copy client config.",
    ),
    ("连接名称", "Connection name"),
    ("已绑定", "Bound"),
    ("尚未绑定终端标签", "No terminal tab bound"),
    ("最近调用", "Last call"),
    ("绑定当前标签", "Bind current tab"),
    ("请先连接目标标签", "Connect the target tab first"),
    (
        "请保存连接，并打开要绑定的终端",
        "Save the connection and open a terminal to bind",
    ),
    ("复制 MCP 配置", "Copy MCP config"),
    ("无法取得程序路径：", "Failed to get executable path: "),
    ("连接操作", "Actions"),
    ("吊销旧配置", "Revoke & rotate ID"),
    ("移除连接", "Remove connection"),
    ("禁止访问", "Denied"),
    ("只读", "Read-only"),
    ("读写", "Read & write"),
    ("仅提交命令", "Commands only"),
    ("全局默认权限", "Global default permission"),
    (
        "使用「继承」的会话会跟随此设置。",
        "Sessions set to \"Inherit\" follow this default.",
    ),
    (
        "禁止读取视口和提交命令。",
        "Blocks both viewport reads and command submissions.",
    ),
    (
        "仅允许读取已绑定终端的视口。",
        "Allows reading the bound terminal viewport only.",
    ),
    (
        "允许读取视口和提交命令建议，每条命令仍需在 RShell 中确认。",
        "Allows viewport reads and command submissions; commands follow your approval setting.",
    ),
    (
        "允许提交命令建议，每条命令仍需在 RShell 中确认。",
        "Allows command submissions only; commands follow your approval setting.",
    ),
    ("会话权限控制", "Per-session permissions"),
    ("本地终端", "Local terminal"),
    ("本机 PowerShell / Shell", "Local PowerShell / Shell"),
    ("搜索会话", "Filter sessions"),
    ("仅单独设置", "Overrides only"),
    ("继承", "Inherit"),
    ("单独设置", "Override"),
    ("生效", "Active"),
    ("保存后", "Pending save"),
    ("没有符合筛选条件的会话。", "No matching sessions."),
    (
        "规则适用于所有获准提交命令的 MCP 连接和会话。",
        "Rules apply to all MCP connections and sessions permitted to submit commands.",
    ),
    ("停用名单", "Disabled"),
    ("白名单", "Allowlist"),
    ("黑名单", "Denylist"),
    (
        "保留已配置的名单。",
        "Keeps configured lists without enforcing them.",
    ),
    (
        "仅名单内的命令可进入确认。空白名单拦截所有命令。",
        "Only listed commands are allowed. An empty allowlist blocks all commands.",
    ),
    (
        "拦截名单内的命令。空黑名单不拦截任何命令。",
        "Listed commands are blocked. An empty denylist blocks nothing.",
    ),
    ("正则匹配", "Regex"),
    ("精确匹配", "Exact"),
    (
        "每行一个正则表达式。搜索整条命令中的匹配，使用 ^ 和 $ 限定边界。",
        "One regex per line. Matches anywhere in the command; use ^ and $ for boundaries.",
    ),
    (
        "每行一条完整命令，包含参数。匹配区分大小写，忽略首尾空白。",
        "One full command with arguments per line. Case-sensitive, trims leading/trailing whitespace.",
    ),
    (
        "搜索命令、来源、会话、时间和状态",
        "Search commands, source, session, time, or status",
    ),
    ("清空历史", "Clear history"),
    ("用户审阅的视口摘要", "User-reviewed viewport summary"),
    ("审阅当前视口并附到记录", "Review current viewport & attach"),
    ("原建议", "Proposed"),
    ("确认文本", "Submitted"),
    ("复制脱敏命令", "Copy redacted command"),
    ("暂无 MCP 调用记录", "No MCP audit records yet"),
    ("审阅输出摘要", "Review output summary"),
    (
        "视口可能含有旧输出。确认后将脱敏摘要保存到本地历史。",
        "The viewport may contain older output. Confirming saves a redacted summary to local history.",
    ),
    ("保存摘要", "Save summary"),
    ("清空本地 MCP 历史？", "Clear local MCP history?"),
    (
        "所有连接的本地命令和读屏记录将删除。",
        "All local command and viewport-read audit records will be deleted.",
    ),
    ("待确认", "Pending"),
    ("待提交", "Submitting"),
    ("已发送", "Submitted"),
    ("提交状态未知", "Unknown"),
    ("已读屏", "Read"),
    ("用户拒绝", "Declined"),
    ("权限拒绝", "Unauthorized"),
    ("命令规则拦截", "Blocked"),
    ("超时", "Timed out"),
    ("已取消", "Cancelled"),
    ("目标未连接", "Disconnected"),
    ("发送失败", "Send failed"),
    ("繁忙", "Busy"),
    ("记录失败", "Audit failed"),
    ("参数无效", "Invalid args"),
    // JumpServer
    ("未分组资产", "Ungrouped assets"),
    ("JumpServer 堡垒机配置", "JumpServer Configuration"),
    ("尚未同步授权资产", "Authorized assets not synced yet"),
    ("取消请求", "Cancel request"),
    ("请求已取消", "Request cancelled"),
    ("立即同步", "Sync now"),
    (
        "等待登录审批，审批完成后请点击检查审批。",
        "Waiting for login approval. Click Check approval once approved.",
    ),
    ("检查审批", "Check approval"),
    ("连接与认证", "Connection & Auth"),
    ("组织与同步", "Organization & Sync"),
    ("默认账号", "Default Accounts"),
    ("服务地址", "Endpoints"),
    ("允许 HTTP", "Allow HTTP"),
    (
        "允许 HTTP（密码、验证码和令牌将明文传输）",
        "Allow HTTP (passwords, MFA codes, and tokens are sent in plaintext)",
    ),
    ("实例名称", "Instance name"),
    ("Web / API 地址", "Web / API URL"),
    ("KoKo SSH 主机", "KoKo SSH host"),
    ("KoKo SSH 端口", "KoKo SSH port"),
    (
        "注意：允许 HTTP 时，密码、验证码和令牌将明文传输。",
        "Warning: HTTP sends passwords, MFA codes, and tokens in plaintext.",
    ),
    ("账号与会话保持", "Account & Session Retention"),
    ("凭据仅存系统凭据存储", "Stored in OS credential store only"),
    (
        "已保存密码，留空沿用",
        "Saved password; leave blank to keep",
    ),
    ("记住登录状态", "Remember login session"),
    (
        "使用后量子加密（ML-KEM-1024）并绑定当前用户与系统盘硬件标识后保存到系统凭据存储，不保存密码",
        "Encrypted with post-quantum ML-KEM-1024 bound to user and OS disk, saved in OS credential store (password not saved).",
    ),
    (
        "有效期以本地与服务端较短值为准。延长保持时间需重新登录。",
        "Uses the shorter of local and server expiry. Extending requires signing in again.",
    ),
    ("登录保持时间", "Session retention"),
    (
        "记住密码，到期自动登录 / 异常断线重连",
        "Remember password for auto re-login and reconnect",
    ),
    (
        "密码经后量子加密（ML-KEM-1024）并绑定当前用户与系统盘硬件标识后保存到系统凭据存储。需要二次验证时会打开验证码弹窗。取消勾选并保存配置会删除密码。",
        "Password is encrypted with post-quantum ML-KEM-1024 and stored in the OS credential store. MFA prompts if required. Unchecking and saving deletes the saved password.",
    ),
    ("当前组织", "Organization"),
    (
        "切换组织后立即重新同步资产",
        "Re-syncs assets immediately after switching organization",
    ),
    ("请选择组织", "Select organization"),
    (
        "请先登录后选择要同步的组织。",
        "Sign in first to choose an organization to sync.",
    ),
    ("资产同步策略", "Asset Sync Policy"),
    (
        "同步失败时保留上次成功列表",
        "Keeps last successful asset list if sync fails",
    ),
    ("自动刷新授权资产", "Auto-refresh authorized assets"),
    ("刷新间隔", "Refresh interval"),
    ("默认连接账号（可选）", "Default login accounts (optional)"),
    ("加载 / 刷新授权账号", "Load / refresh accounts"),
    ("正在获取授权资产列表…", "Fetching authorized asset list..."),
    ("选择候选", "Pick account"),
    ("一级默认账号", "1st priority account"),
    ("二级默认账号", "2nd priority account"),
    ("三级默认账号", "3rd priority account"),
    ("不指定", "Unspecified"),
    (
        "按一级 → 二级 → 三级匹配授权账号；无匹配或有歧义时手动选择。修改后请点击保存配置。",
        "Matches accounts in 1st → 2nd → 3rd order; prompts if unmatched or ambiguous. Click Save settings after editing.",
    ),
    ("退出并清除登录…", "Sign out & clear…"),
    ("登录并同步", "Sign in & sync"),
    (
        "当前已登录，如需重新登录请先退出登录",
        "Already signed in. Sign out first to sign in again.",
    ),
    ("退出 JumpServer 登录？", "Sign out of JumpServer?"),
    (
        "此操作会清除本机保存的登录状态和密码。已连接的终端可继续使用。",
        "Clears saved session state and password on this device. Active terminals stay open.",
    ),
    ("退出并清除", "Sign out & clear"),
    ("JumpServer 二次验证", "JumpServer MFA"),
    ("账号", "Account"),
    ("认证方式", "Method"),
    ("支持切换多种 MFA", "Switch MFA method"),
    ("验证码", "Verification code"),
    ("输入二次验证码", "Enter verification code"),
    ("发送验证码", "Send code"),
    ("验证码已发送", "Verification code sent"),
    ("Enter 提交 · Esc 取消", "Enter to submit · Esc to cancel"),
    ("验证并继续", "Verify & continue"),
    ("取消验证", "Cancel"),
    ("选择 JumpServer 授权账号", "Select JumpServer Account"),
    ("本次连接用户名", "Username for this connection"),
    (
        "本次连接密码（不保存）",
        "Password for this connection (not saved)",
    ),
    ("通过 JumpServer 连接", "Connect via JumpServer"),
    ("资产信息", "Asset Info"),
    ("复制地址", "Copy Address"),
    ("JumpServer 资产信息", "JumpServer Asset Info"),
    ("基本信息", "Basic Information"),
    ("资产名称", "Asset Name"),
    ("主机地址", "Host Address"),
    ("状态", "Status"),
    ("已启用", "Active"),
    ("已停用", "Inactive"),
    ("所属组织", "Organization"),
    ("所属节点", "Nodes"),
    ("未分组", "Ungrouped"),
    ("平台", "Platform"),
    ("资产类型", "Asset Type"),
    ("连通性", "Connectivity"),
    ("资产 ID", "Asset ID"),
    ("资产 ID：", "Asset ID: "),
    ("堡垒机实例", "Bastion Instance"),
    ("标签", "Labels"),
    ("备注", "Comment"),
    ("授权协议与账号", "Authorized Protocols & Accounts"),
    ("授权协议：", "Protocols: "),
    ("授权账号：", "Accounts: "),
    (
        "正在从 JumpServer 获取实时详情…",
        "Fetching live details from JumpServer...",
    ),
    (
        "未登录，仅显示本地缓存信息",
        "Not signed in; showing locally cached info only",
    ),
    (
        "点击刷新以加载实时详情",
        "Click Refresh to load live details",
    ),
    ("手动输入密码", "Manual password"),
    (
        "通过 JumpServer 连接；连接时检查 SSH 授权",
        "Connect via JumpServer; SSH authorization is checked on connect",
    ),
    ("身份验证器", "Authenticator (OTP)"),
    ("短信验证码", "SMS code"),
    ("邮件验证码", "Email code"),
    (
        "查看验证器动态口令",
        "Enter the code from your authenticator app",
    ),
    (
        "向绑定手机号发送一次性验证码",
        "Send a one-time code to your phone",
    ),
    (
        "向绑定邮箱发送一次性验证码",
        "Send a one-time code to your email",
    ),
    ("配置保存已提交", "Settings save submitted"),
    (
        "配置有未保存修改，请先保存配置",
        "Unsaved changes; please save settings first",
    ),
    (
        "已取消 MFA 验证，请重新登录",
        "MFA cancelled; please sign in again",
    ),
    ("本地命令历史", "Command History"),
    ("命令历史", "Command History"),
    ("跨主机历史与排查", "Cross-Host Command History"),
    ("仅看报错", "Errors Only"),
    ("事故时间轴", "Timeline"),
    ("全部来源", "All Sources"),
    ("手动 / 粘贴", "Manual / Paste"),
    ("全部主机", "All Hosts"),
    ("当前主机", "Current Host"),
    ("仅当前会话主机", "Current Session Host Only"),
    ("回填草稿", "Insert Draft"),
    ("复制到终端", "Copy to Terminal"),
    ("AI 排查", "Ask AI"),
    ("复制命令", "Copy Command"),
    ("复制输出", "Copy Output"),
    ("疑似报错", "Error Hint"),
    ("TUI 已静默", "TUI Silenced"),
    ("显示 / 隐藏本地命令历史", "Show / Hide Command History"),
    ("跨主机排查", "Cross-Host History"),
    ("独立窗口", "Pop Out"),
    ("松手弹出为独立窗口", "Release to open in standalone window"),
    ("松手弹出为浮窗", "Release to pop out as floating panel"),
    (
        "弹出为独立窗口（也可按住直接拖出）",
        "Pop out as standalone window (or drag out)",
    ),
    (
        "弹出为浮窗（也可按住直接拖出）",
        "Pop out as floating panel (or drag out)",
    ),
    (
        "弹出为独立窗口，可自由拖出主窗口并调节大小",
        "Open in a standalone window that can be dragged outside and resized freely",
    ),
    (
        "收起详情，回到全宽列表",
        "Close details and return to full-width list",
    ),
    ("执行命令（已脱敏）", "Command (Redacted)"),
    (
        "关联输出快照 / 排查上下文（仅保存最后 1000 字）",
        "Output Snapshot / Context (Last 1000 Characters Only)",
    ),
    ("默认", "Default"),
    ("快捷", "Quick"),
    ("显示与交互", "Display & Interaction"),
    ("连接与工作流", "Connections & Workflow"),
    ("智能辅助", "AI & Automation"),
    ("界面外观", "Appearance"),
    ("界面风格与外观", "Appearance & Style"),
    ("恢复默认风格", "Reset Style"),
    (
        "自定义主题、强调色、全局字体大小、信息密度、圆角与侧边栏图标，所有页面即时同步。",
        "Customize theme presets, accent color, global font size, density, corners, and sidebar icons across all pages instantly.",
    ),
    ("主题预设", "Theme Presets"),
    ("更多经典配色", "More Palettes"),
    ("经典配色", "Palette"),
    ("明暗模式", "Mode"),
    ("清朗极简", "Minimal Light"),
    (
        "T3 / Linear 浅色工作台",
        "T3 / Linear clean light workspace",
    ),
    ("午夜深空", "Midnight Space"),
    ("低疲劳暗色工程界面", "Low-fatigue dark engineering UI"),
    ("暖纸护眼", "Warm Paper"),
    ("温润米白羊皮纸调", "Warm parchment tone for long sessions"),
    ("石墨冷灰", "Cool Slate"),
    ("冷静专业蓝灰质感", "Calm professional blue-slate texture"),
    ("强调色（6 种）", "Accent Color (6)"),
    ("墨黑默认", "Ink Default"),
    ("靛紫", "Indigo"),
    ("翡翠绿", "Emerald"),
    ("琥珀橙", "Amber"),
    ("玫瑰红", "Rose"),
    ("整体字体大小", "Global Font Size"),
    (
        "等比调节侧边栏、面板、对话消息与设置页的全部文字字号（支持 11px – 18px）",
        "Proportionally scale text across sidebars, panels, chat messages, and settings (11px – 18px)",
    ),
    ("小", "S"),
    ("标准", "Default"),
    ("稍大", "M"),
    ("大", "L"),
    ("特大", "XL"),
    ("界面信息密度", "Interface Density"),
    (
        "控制侧边栏行高、面板内边距与工作区分屏留白",
        "Adjust sidebar row height, panel padding, and workspace split spacing",
    ),
    ("紧凑高效", "Compact"),
    ("标准均衡", "Balanced"),
    ("舒展宽松", "Relaxed"),
    ("组件圆角风格", "Corner Radius"),
    (
        "调整卡片、按钮、输入框与徽章的边角弧度",
        "Adjust corner roundness of cards, buttons, inputs, and badges",
    ),
    ("利落", "Sharp"),
    ("柔和", "Soft"),
    ("侧边栏图标风格", "Sidebar Icon Style"),
    (
        "选择极简线性矢量图标，或原生彩色首字项目徽章",
        "Choose minimal linear vector icons or native color initial badges",
    ),
    ("极简线性", "Linear"),
    ("彩色徽章", "Color Badge"),
    ("界面语言与字体", "Language & UI Font"),
    (
        "切换后立即生效；系统字体不可用时回退 Geist",
        "Applies immediately; falls back to Geist if system font is unavailable",
    ),
    ("作用范围", "Scope"),
    ("历史", "History"),
    ("搜索主机、IP…", "Search host, IP…"),
    ("未连接", "Disconnected"),
    ("终端演示 · 无远程连接", "Terminal demo · offline"),
    // Settings: Data Encryption & Vault Unlock
    ("安全与加密", "Security & Encryption"),
    ("数据加密", "Encryption"),
    ("数据加密与解锁…", "Data encryption & unlock…"),
    (
        "设置 · 数据加密与解锁方式",
        "Settings · Data Encryption & Unlock Modes",
    ),
    (
        "底层均采用 ML-KEM-1024 + AES-256-GCM，切换保护方式仅重封装 pqc_master.key，无需重加密数据库",
        "Backed by ML-KEM-1024 + AES-256-GCM; switching modes only rewraps pqc_master.key without re-encrypting databases",
    ),
    ("导出密钥到其他电脑...", "Export key to another PC..."),
    ("从备份导入密钥...", "Import key from backup..."),
    ("当前启用", "Active"),
    (
        "① 系统默认保护（Windows DPAPI）",
        "① System Default Protection (Windows DPAPI)",
    ),
    (
        "主密钥绑定当前 Windows 用户凭据与系统盘序列号，登录系统后无感使用，无需输入主密码或插入 U 盘。",
        "Binds the master key to your Windows user credentials and system disk serial; unlocks seamlessly after Windows sign-in without a master password or USB key.",
    ),
    ("切回系统默认保护...", "Switch back to Windows DPAPI..."),
    (
        "② 主密码加密（锁屏 / 注销 / 重启后需验证主密码）",
        "② Master Password (Required after Win+L lock / logoff / reboot)",
    ),
    (
        "采用 Argon2id + DPAPI 加密主密钥；会话令牌仅驻留内核易失内存（绑定 Logon LUID），按下 Win+L 锁屏、注销或重启电脑时自动清除令牌并锁定。",
        "Wraps the master key with Argon2id + DPAPI; the session token lives only in LSA volatile memory (bound to Logon LUID) and automatically clears and locks on Win+L screen lock, logoff, or reboot.",
    ),
    ("启用主密码加密...", "Enable master password..."),
    ("修改主密码...", "Change master password..."),
    ("立即锁定会话", "Lock session now"),
    (
        "③ U 盘隐藏分区加密（插入 U 盘才能读 · 拔出即锁）",
        "③ USB Hidden Volume Key (Plug to Read · Unplug to Lock)",
    ),
    (
        "类 1Password 双因子：将 256-bit 随机密钥写入 U 盘 16MB 无盘符隐藏卷（此电脑不可见，免 UAC 读取），与本机 DPAPI 联合解封。",
        "1Password-style two-factor protection: stores a 256-bit random key in a 16 MB driveless USB hidden volume (invisible in Explorer, UAC-free read), unsealing jointly with local DPAPI.",
    ),
    ("写入并启用 U 盘钥匙...", "Provision & enable USB key..."),
    ("更换 U 盘钥匙...", "Replace USB key..."),
    ("数据保险库已锁定", "Data Vault Locked"),
    ("解锁保险库", "Unlock Vault"),
    (
        "正在验证并解封主密钥…",
        "Verifying and unsealing master key…",
    ),
    (
        "当前启用主密码保护（绑定 Windows 登录会话 LUID）。请输入主密码解封本机后量子主密钥。",
        "Master password protection is active (bound to Windows Logon LUID). Enter your master password to unseal the local post-quantum master key.",
    ),
    (
        "未检测到绑定的 U 盘隐藏钥匙，保险库已自动锁定并擦除内存主密钥。插入原 U 盘后将自动恢复解锁。",
        "Bound USB key not detected — the vault locked automatically and wiped the master key from RAM. Plug the USB key back in to unlock automatically.",
    ),
    ("立即检测 U 盘", "Check USB now"),
    (
        "导出跨设备主密钥备份 (.rkm)",
        "Export Portable Master Key (.rkm)",
    ),
    (
        "从备份导入主密钥 (.rkm)",
        "Import Portable Master Key (.rkm)",
    ),
    ("设置传输保护口令", "Transfer passphrase"),
    ("确认传输保护口令", "Confirm transfer passphrase"),
    ("输入传输保护口令", "Enter transfer passphrase"),
    (
        "两次输入的传输口令不一致",
        "Transfer passphrases do not match",
    ),
    ("当前主密码", "Current master password"),
    ("设置新主密码", "New master password"),
    ("确认新主密码", "Confirm new master password"),
    ("选择位置并导出...", "Choose location & export..."),
    ("导入并重绑本机密钥", "Import & bind to this PC"),
    (
        "我已知晓导入将覆盖本机当前的 pqc_master.key",
        "I understand importing will replace the current local pqc_master.key",
    ),
    ("配置 U 盘隐藏分区钥匙", "Provision USB Hidden Volume Key"),
    ("刷新 U 盘列表", "Refresh USB drives"),
    ("正在扫描可移动 U 盘…", "Scanning removable USB drives…"),
    (
        "未检测到可移动 U 盘（已自动排除系统盘与固定硬盘）。请插入 U 盘后点击刷新。",
        "No removable USB drives detected (system and fixed disks are excluded). Insert a USB drive and click Refresh.",
    ),
    ("写入钥匙并启用", "Write key & enable"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn translates_only_in_english_and_falls_back_to_source() {
        set_language(Language::Zh);
        assert_eq!(tr("重新连接"), "重新连接");
        set_language(Language::En);
        assert_eq!(tr("重新连接"), "Reconnect");
        assert_eq!(
            tr("启用命令行（CLI）"),
            "Enable command-line interface (CLI)"
        );
        assert_eq!(tr("尚未收录的文字"), "尚未收录的文字");
        set_language(Language::Zh);
    }

    #[test]
    fn language_from_locale_selects_chinese_for_china_and_english_otherwise() {
        for locale in ["zh-CN", "zh_CN.UTF-8", "zh-Hans", "zh-TW", "zh", "en-CN"] {
            assert_eq!(
                language_from_locale(locale),
                Language::Zh,
                "expected Chinese for {locale}"
            );
        }
        for locale in ["en-US", "en_GB.UTF-8", "ja-JP", "de-DE", "fr-FR", "C", ""] {
            assert_eq!(
                language_from_locale(locale),
                Language::En,
                "expected English for {locale}"
            );
        }
    }

    #[test]
    fn dictionary_has_no_duplicate_keys_or_empty_values() {
        let mut seen = HashSet::new();
        for (zh, en) in ENGLISH {
            assert!(seen.insert(*zh), "duplicate i18n key: {zh}");
            assert!(!en.is_empty(), "empty English value for key: {zh}");
        }
    }
}
