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

/// 按当前语言返回界面文字；中文模式或词典未收录时返回原文。
pub fn tr(text: &'static str) -> &'static str {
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
    ("新建会话", "New session"),
    ("新建文件夹", "New folder"),
    ("设置", "Settings"),
    ("清除搜索", "Clear search"),
    ("所有会话", "All sessions"),
    ("保存常用服务器", "Save frequently used servers"),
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
    ("关闭当前标签", "Close current tab"),
    ("关闭其他标签", "Close other tabs"),
    ("关闭所有本地标签", "Close all local tabs"),
    ("关闭断开的连接", "Close disconnected tabs"),
    ("关闭所有标签", "Close all tabs"),
    ("关闭标签", "Close tab"),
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
    ("显示 / 隐藏会话管理器", "Show / hide session manager"),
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
    ("关于 RShell…", "About RShell…"),
    ("检查更新…", "Check for updates…"),
    ("分屏", "Split"),
    ("合并终端分屏", "Merge terminal panes"),
    ("会话", "Sessions"),
    ("最小化", "Minimize"),
    ("还原", "Restore"),
    ("最大化", "Maximize"),
    ("关闭", "Close"),
    ("快捷管理", "Shortcuts"),
    ("管理快捷栏", "Manage shortcut bar"),
    (
        "拖入会话或点「快捷管理」固定到快捷栏",
        "Drag a session here or click Shortcuts to pin it",
    ),
    ("查看信息", "View info"),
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
    ("会话管理器", "Session manager"),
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
    ("地址栏", "Address bar"),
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
    // SFTP
    ("传输（下载）", "Transfer (download)"),
    ("传输（上传）", "Transfer (upload)"),
    ("删除…", "Delete…"),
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
    ("清除", "Clear"),
    ("名称", "Name"),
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
    (
        "暂无任务。选择文件或文件夹后上传 / 下载，或直接拖动。",
        "No transfers yet. Select files or folders to upload/download, or drag them across.",
    ),
    // AI panel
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
    // settings
    ("外观与终端", "Appearance & Terminal"),
    ("连接与保活", "Connection & Keepalive"),
    ("快捷键", "Shortcuts"),
    ("界面语言", "Interface language"),
    ("简体中文", "简体中文"),
    (
        "切换后立即生效；未收录翻译的文字保持简体中文。",
        "Applies immediately; untranslated text stays in Simplified Chinese.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_only_in_english_and_falls_back_to_source() {
        set_language(Language::Zh);
        assert_eq!(tr("重新连接"), "重新连接");
        set_language(Language::En);
        assert_eq!(tr("重新连接"), "Reconnect");
        assert_eq!(tr("尚未收录的文字"), "尚未收录的文字");
        set_language(Language::Zh);
    }
}
