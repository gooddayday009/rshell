use crate::config::{Profile, Protocol};
use anyhow::{Context, Result, bail};
use regex::{Regex, RegexSet};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const MAX_DB_RECORDS: usize = 50_000;
pub const MAX_RECORDS: usize = 5000;
pub const MAX_COMMAND_BYTES: usize = 4096;
pub const MAX_OUTPUT_CHARS: usize = 1000;
pub const MAX_IGNORE_PATTERNS_BYTES: usize = 8192;
pub const OUTPUT_HEAD_LINES: usize = 0;
pub const OUTPUT_TAIL_LINES: usize = MAX_OUTPUT_CHARS;
const LEGACY_JSONL_MAX_BYTES: u64 = 5 * 1024 * 1024;
const MAX_COLLECTOR_LINE_BYTES: usize = MAX_OUTPUT_CHARS * 4;

fn enabled_true() -> bool {
    true
}

pub fn default_ignore_patterns() -> String {
    "^(clear|cls|exit|logout)$\n^:(w|q|wq|wq!|q!|x|x!|e!|qall!?)$".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommandHistorySettings {
    #[serde(default = "enabled_true")]
    pub enabled: bool,
    #[serde(default = "enabled_true")]
    pub capture_output: bool,
    /// Suppress capture while TermMode::ALT_SCREEN is active (protects vim/less/htop from noise).
    #[serde(default = "enabled_true")]
    pub ignore_alt_screen: bool,
    #[serde(default = "default_ignore_patterns")]
    pub ignore_patterns: String,
}

impl Default for CommandHistorySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            capture_output: true,
            ignore_alt_screen: true,
            ignore_patterns: default_ignore_patterns(),
        }
    }
}

#[derive(Clone, Default)]
pub struct CompiledIgnoreRules(Option<RegexSet>);

impl CompiledIgnoreRules {
    pub fn is_match(&self, text: &str) -> bool {
        self.0.as_ref().is_some_and(|set| set.is_match(text))
    }
}

impl CommandHistorySettings {
    pub fn validate(&self) -> Result<()> {
        if self.ignore_patterns.len() > MAX_IGNORE_PATTERNS_BYTES {
            bail!("命令历史忽略规则长度不能超过 8192 字节");
        }
        let _ = self.compile_ignore_rules()?;
        Ok(())
    }

    pub fn compile_ignore_rules(&self) -> Result<CompiledIgnoreRules> {
        let patterns: Vec<&str> = self
            .ignore_patterns
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if patterns.is_empty() {
            return Ok(CompiledIgnoreRules(None));
        }
        if patterns.len() > 128 {
            bail!("命令历史忽略规则最多支持 128 条");
        }
        RegexSet::new(patterns)
            .map(|set| CompiledIgnoreRules(Some(set)))
            .context("命令历史忽略正则无效")
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CommandSource {
    #[default]
    Manual,
    Paste,
    Cli,
    Mcp,
    Ai,
}

impl CommandSource {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Paste => "paste",
            Self::Cli => "cli",
            Self::Mcp => "mcp",
            Self::Ai => "ai",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "paste" => Self::Paste,
            "cli" => Self::Cli,
            "mcp" => Self::Mcp,
            "ai" => Self::Ai,
            _ => Self::Manual,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Manual => "手动输入",
            Self::Paste => "粘贴",
            Self::Cli => "CLI",
            Self::Mcp => "MCP",
            Self::Ai => "AI",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Paste => "Paste",
            Self::Cli => "CLI",
            Self::Mcp => "MCP",
            Self::Ai => "AI",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandRecord {
    pub id: Uuid,
    pub timestamp_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub host_key: String,
    pub host_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd_hint: Option<String>,
    pub command: String,
    #[serde(default)]
    pub source: CommandSource,
    #[serde(default)]
    pub is_tui: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub has_error_hint: bool,
    #[serde(default)]
    pub output_excerpt: String,
}

pub fn now_timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub fn display_timestamp_ms(ts_ms: i64) -> String {
    let secs = ts_ms.div_euclid(1000);
    time::OffsetDateTime::from_unix_timestamp(secs)
        .map(|utc| {
            format!(
                "{} {:02}:{:02}:{:02} UTC",
                utc.date(),
                utc.hour(),
                utc.minute(),
                utc.second()
            )
        })
        .unwrap_or_default()
}

pub fn display_relative_age(ts_ms: i64, now_ms: i64, english: bool) -> String {
    let delta_secs = now_ms.saturating_sub(ts_ms).max(0) / 1000;
    if delta_secs < 5 {
        if english {
            "just now".into()
        } else {
            "刚刚".into()
        }
    } else if delta_secs < 60 {
        if english {
            format!("{delta_secs}s ago")
        } else {
            format!("{delta_secs} 秒前")
        }
    } else if delta_secs < 3600 {
        let m = delta_secs / 60;
        if english {
            format!("{m}m ago")
        } else {
            format!("{m} 分钟前")
        }
    } else if delta_secs < 86400 {
        let h = delta_secs / 3600;
        if english {
            format!("{h}h ago")
        } else {
            format!("{h} 小时前")
        }
    } else {
        let d = delta_secs / 86400;
        if english {
            format!("{d}d ago")
        } else {
            format!("{d} 天前")
        }
    }
}

pub fn display_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let mins = ms / 60_000;
        let secs = (ms % 60_000) / 1000;
        format!("{mins}m{secs:02}s")
    }
}

/// Normalize `(host_key, host_label)` across GUI tabs, MCP, AI, and `rshell-cli`
/// so commands targeting the same host aggregate cleanly.
pub fn host_identity(
    profile: &Profile,
    is_local: bool,
    jumpserver_asset_label: Option<&str>,
) -> (String, String) {
    if is_local {
        let label = if profile.name.trim().is_empty() {
            "Local Shell".to_string()
        } else {
            profile.name.trim().to_string()
        };
        let key = format!("local:{}", label.to_ascii_lowercase());
        return (key, label);
    }
    if let Some(asset) = jumpserver_asset_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return (
            format!("jumpserver:{}", asset.to_lowercase()),
            asset.to_string(),
        );
    }
    let endpoint = profile.endpoint();
    let key = match profile.protocol {
        Protocol::Ssh => format!("ssh:{}", endpoint.to_lowercase()),
        Protocol::Telnet => endpoint.to_lowercase(),
        Protocol::Serial => format!("serial:{}", profile.serial.port_name.to_ascii_uppercase()),
    };
    let label = if profile.name.trim().is_empty() || profile.name == "新会话" {
        endpoint
    } else {
        profile.name.trim().to_string()
    };
    (key, label)
}

struct RedactRules {
    url_creds: Regex,
    sshpass: Regex,
    curl_user_flag: Regex,
    cli_secret_flag: Regex,
    login_short_pass: Regex,
    openssl_pass: Regex,
    mysql_short_pass: Regex,
    redis_auth_flag: Regex,
    ps_secure: Regex,
    kv_secret: Regex,
    auth_header: Regex,
    known_tokens: Regex,
    builtin_vi_cmd: Regex,
    fallback_prompt: Regex,
}

fn rules() -> &'static RedactRules {
    static RULES: OnceLock<RedactRules> = OnceLock::new();
    RULES.get_or_init(|| RedactRules {
        url_creds: Regex::new(r"([a-zA-Z][a-zA-Z0-9+.-]*://)([^/\s@:]*:[^/\s@]+)@").unwrap(),
        sshpass: Regex::new(r"(?i)\b(sshpass\s+-p\s*)(\x22[^\x22]*\x22|'[^']*'|[^\s;|&]+)")
            .unwrap(),
        curl_user_flag: Regex::new(
            r"(?i)(\s(?:-u|--user)(?:\s+|=))(\x22[^\x22\r\n]*:[^\x22\r\n]*\x22|'[^'\r\n]*:[^'\r\n]*'|[^\s;|&:'\x22]*:[^\s;|&'\x22]+)",
        )
        .unwrap(),
        cli_secret_flag: Regex::new(
            r"(?i)(--(?:[a-z0-9-]+-)?(?:password|passwd|pass|pwd|secret|token|api-?key|access-?key|secret-?key|private-?key|client-?secret|auth-?token|passphrase)(?:\s+|=))(\x22[^\x22]*\x22|'[^']*'|[^\s;|&]+)",
        )
        .unwrap(),
        login_short_pass: Regex::new(
            r"(?i)\b((?:docker|podman|helm|nerdctl)\b[^\n;|]*?\blogin\b[^\n;|]*?\s-p\s*)(\x22[^\x22]*\x22|'[^']*'|[^\s;|&]+)",
        )
        .unwrap(),
        openssl_pass: Regex::new(r"(?i)\b(pass:)(\x22[^\x22]*\x22|'[^']*'|[^\s;|&]+)").unwrap(),
        mysql_short_pass: Regex::new(
            r"(?i)\b((?:mysql|mysqldump|mysqladmin|mariadb)\b[^\n;|]*?\s-p)([^\s;|&'\x22]+|\x22[^\x22]*\x22|'[^']*')",
        )
        .unwrap(),
        redis_auth_flag: Regex::new(
            r"(?i)\b(redis-cli\b[^\n;|]*?\s-a\s+)(\x22[^\x22]*\x22|'[^']*'|[^\s;|&]+)",
        )
        .unwrap(),
        ps_secure: Regex::new(
            r"(?i)\b(ConvertTo-SecureString\s+(?:-String\s+)?)(\x22[^\x22]*\x22|'[^']*'|[^\s|;]+)",
        )
        .unwrap(),
        kv_secret: Regex::new(
            r"(?i)\b([A-Za-z0-9_.-]*(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|secret[_-]?key|private[_-]?key|client[_-]?secret|auth[_-]?token|passphrase))(\s*[:=]\s*)(\x22[^\x22]*\x22|'[^']*'|[^\s;|&,]+)",
        )
        .unwrap(),
        auth_header: Regex::new(
            r"(?i)\b(authorization\s*[:=]\s*(?:bearer|basic|token|digest)\s+)([^\s\x22'|;&]+)",
        )
        .unwrap(),
        known_tokens: Regex::new(
            r"\b(sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[baprs]-[A-Za-z0-9-]{16,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{5,})\b",
        )
        .unwrap(),
        builtin_vi_cmd: Regex::new(r"^:(w|q|wq|wq!|q!|x|x!|e!|qall!?)$").unwrap(),
        fallback_prompt: Regex::new(
            r"^(?:\([^)\r\n]{1,48}\)\s+)?(?:PS\s+([A-Za-z]:\\[^>\r\n]*)>\s*|RShell\s+([^>\r\n]+)>\s*|([A-Za-z]:\\[^>\r\n]*)>\s*|\[?[\w.-]+@[\w.-]+(?:[:\s]([^\]$#>%\r\n]{1,120}))?\]?\s*[$#>%]\s+|[a-zA-Z0-9_.-]{1,24}-\d+\.\d+[$#]\s+|[❯➜]\s+)",
        )
        .unwrap(),
    })
}

fn sanitize_controls(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            '\n' => Some('\n'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

fn truncate_utf8(mut s: String, max_bytes: usize) -> String {
    if s.len() > max_bytes {
        let end = s.floor_char_boundary(max_bytes);
        s.truncate(end);
    }
    s
}

fn redact_common(text: &str, max_bytes: usize) -> String {
    let cleaned = sanitize_controls(text);
    let raw_lines: Vec<&str> = cleaned.split('\n').collect();
    let mut redacted_lines: Vec<String> = Vec::with_capacity(raw_lines.len());
    let mut pem = false;
    let mut last_omission_boundary = 0usize;

    for line in raw_lines {
        if line.starts_with("... [") && line.ends_with("] ...") {
            // Head/tail omission boundary: reset forward PEM state, remember boundary for orphan `-----END`.
            pem = false;
            redacted_lines.push(line.to_string());
            last_omission_boundary = redacted_lines.len();
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let begin_pos = lower.rfind("-----begin ");
        let end_pos = lower.rfind("-----end ");
        if begin_pos.is_some() {
            pem = true;
        }
        if !pem && end_pos.is_some() {
            // Orphan `-----END` (its `-----BEGIN` was truncated into the omitted middle section):
            // retroactively scrub every line from `last_omission_boundary` through this line!
            for prev in &mut redacted_lines[last_omission_boundary..] {
                *prev = "[已遮盖密钥块]".to_string();
            }
            redacted_lines.push("[已遮盖密钥块]".to_string());
            continue;
        }
        if pem {
            redacted_lines.push("[已遮盖密钥块]".to_string());
            if let Some(end) = end_pos
                && begin_pos.is_none_or(|begin| end > begin)
            {
                pem = false;
            }
            continue;
        }
        redacted_lines.push(line.to_string());
    }
    let lines_out = redacted_lines.join("\n");

    let r = rules();
    let mut out = r
        .url_creds
        .replace_all(&lines_out, "${1}[已遮盖]@")
        .into_owned();
    out = r.sshpass.replace_all(&out, "${1}[已遮盖]").into_owned();
    out = r
        .curl_user_flag
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r
        .cli_secret_flag
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r
        .login_short_pass
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r
        .openssl_pass
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r
        .mysql_short_pass
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r
        .redis_auth_flag
        .replace_all(&out, "${1}[已遮盖]")
        .into_owned();
    out = r.ps_secure.replace_all(&out, "${1}[已遮盖]").into_owned();
    out = r.auth_header.replace_all(&out, "${1}[已遮盖]").into_owned();
    out = r
        .kv_secret
        .replace_all(&out, "${1}${2}[已遮盖]")
        .into_owned();
    out = r
        .known_tokens
        .replace_all(&out, "[已遮盖令牌]")
        .into_owned();
    truncate_utf8(out, max_bytes)
}

pub fn redact_command(command: &str) -> String {
    redact_common(command.trim(), MAX_COMMAND_BYTES)
}

pub fn redact_output(output: &str) -> String {
    // Redact before taking the suffix so truncation cannot remove a secret's label.
    let redacted = redact_common(output.trim_end(), usize::MAX);
    let start = redacted
        .char_indices()
        .rev()
        .nth(MAX_OUTPUT_CHARS - 1)
        .map(|(i, _)| i)
        .unwrap_or(0);
    redacted[start..].to_owned()
}

pub fn is_secret_prompt(prompt_or_line: &str) -> bool {
    let trimmed = prompt_or_line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    let ends_like_prompt = trimmed.ends_with(':')
        || trimmed.ends_with('：')
        || lower.ends_with(")?")
        || lower.ends_with("]?");
    if !ends_like_prompt {
        return false;
    }
    [
        "password",
        "passphrase",
        "secret",
        "verification code",
        "one-time",
        "otp",
        "mfa",
        "2fa",
        "pin",
        "token",
        "密码",
        "口令",
        "验证码",
        "动态码",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub fn is_interactive_confirmation_prompt(prompt_or_line: &str) -> bool {
    let lower = prompt_or_line.trim().to_ascii_lowercase();
    [
        "[y/n]",
        "(y/n)",
        "(yes/no",
        "[yes/no",
        "press enter to continue",
        "hit enter to continue",
        "--more--",
        "(end)",
    ]
    .iter()
    .any(|pat| lower.ends_with(pat) || lower.contains(pat))
}

pub fn should_ignore_command(
    command: &str,
    prompt_context: Option<&str>,
    custom_ignore: &CompiledIgnoreRules,
) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return true;
    }
    if rules().builtin_vi_cmd.is_match(trimmed) {
        return true;
    }
    if let Some(prompt) = prompt_context
        && is_interactive_confirmation_prompt(prompt)
        && matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "y" | "n" | "yes" | "no" | "q"
        )
    {
        return true;
    }
    if custom_ignore.is_match(trimmed) {
        return true;
    }
    false
}

/// Extract `(command, cwd_hint)` from a terminal logical line using either the captured
/// prompt baseline or common shell prompt patterns.
pub fn extract_command_from_line(
    full_line: &str,
    prompt_baseline: Option<&str>,
) -> (String, Option<String>) {
    if let Some(baseline) = prompt_baseline.filter(|b| !b.is_empty()) {
        let base_trimmed = baseline.trim_end_matches(' ');
        if full_line == base_trimmed {
            return (String::new(), extract_cwd_from_prompt(baseline));
        }
        if let Some(rest) = full_line.strip_prefix(baseline) {
            return (rest.trim().to_string(), extract_cwd_from_prompt(baseline));
        }
        if !base_trimmed.is_empty()
            && let Some(rest) = full_line.strip_prefix(base_trimmed)
            && rest.starts_with(' ')
        {
            return (rest.trim().to_string(), extract_cwd_from_prompt(baseline));
        }
    }

    if let Some(caps) = rules().fallback_prompt.captures(full_line) {
        let m = caps.get(0).unwrap();
        let rest = full_line[m.end()..].trim().to_string();
        let cwd = caps
            .get(1)
            .or_else(|| caps.get(2))
            .or_else(|| caps.get(3))
            .or_else(|| caps.get(4))
            .map(|c| c.as_str().trim().to_string())
            .filter(|s| !s.is_empty());
        return (rest, cwd);
    }

    (full_line.trim().to_string(), None)
}

pub fn extract_cwd_from_prompt(prompt: &str) -> Option<String> {
    let caps = rules().fallback_prompt.captures(prompt)?;
    caps.get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))
        .or_else(|| caps.get(4))
        .map(|c| c.as_str().trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn looks_like_shell_prompt(line: &str) -> bool {
    let trimmed = line.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(caps) = rules().fallback_prompt.captures(trimmed)
        && caps.get(0).unwrap().end() == trimmed.len()
    {
        return true;
    }
    // Common bare prompts at end of output: `root@host:~#`, `sh-5.1$`, `>>>`
    (trimmed.ends_with('#')
        || trimmed.ends_with('$')
        || trimmed.ends_with('%')
        || trimmed.ends_with('>'))
        && trimmed.len() <= 140
        && !trimmed.contains("-->")
        && !trimmed.starts_with('<')
}

pub fn detect_error_hint(output: &str, exit_code: Option<i32>) -> bool {
    if let Some(code) = exit_code {
        return code != 0;
    }
    if output.trim().is_empty() {
        return false;
    }
    let lower = output.to_ascii_lowercase();
    [
        "command not found",
        "not recognized as the name of a cmdlet",
        "not recognized as an internal or external command",
        "no such file or directory",
        "permission denied",
        "access is denied",
        "operation not permitted",
        "connection refused",
        "connection timed out",
        "no route to host",
        "network is unreachable",
        "address already in use",
        "no space left on device",
        "disk quota exceeded",
        "segmentation fault",
        "traceback (most recent call last)",
        "fullyqualifiederrorid",
        "parsererror",
        "syntax error",
        "unknown directive",
        "test failed",
        "[emerg]",
        "[crit]",
        "[alert]",
        "fatal:",
        "fatal ",
        "panic:",
        "error:",
        "failed to ",
        "authentication failed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Assemble a bounded, redacted output excerpt from captured terminal logical lines.
pub fn format_terminal_output_excerpt(
    completed_lines: &[String],
    active_cursor_line: Option<&str>,
    _omitted_lines: usize,
) -> String {
    let mut lines: Vec<&str> = completed_lines.iter().map(String::as_str).collect();
    if let Some(cursor_line) = active_cursor_line
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        && !looks_like_shell_prompt(cursor_line)
        && !is_secret_prompt(cursor_line)
    {
        lines.push(cursor_line);
    }
    // Trim leading/trailing blank lines.
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return String::new();
    }

    let raw = lines.join("\n");
    redact_output(&raw)
}

/// Constant-memory streaming collector for `rshell-cli exec` stdout/stderr.
#[derive(Default)]
pub struct BoundedLineCollector {
    tail: VecDeque<String>,
    current: VecDeque<u8>,
    // Keep the start of oversized lines for redaction before discarding their middle.
    current_prefix: Vec<u8>,
    current_bytes: usize,
}

impl BoundedLineCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.finish_line();
            } else if b != b'\r' {
                if self.current_prefix.len() < MAX_COLLECTOR_LINE_BYTES {
                    self.current_prefix.push(b);
                }
                self.current_bytes = self.current_bytes.saturating_add(1);
                if self.current.len() >= MAX_COLLECTOR_LINE_BYTES {
                    self.current.pop_front();
                }
                self.current.push_back(b);
            }
        }
    }

    fn finish_line(&mut self) {
        let mut raw = Vec::new();
        if self.current_bytes > MAX_COLLECTOR_LINE_BYTES {
            raw.extend_from_slice(&self.current_prefix);
            // Avoid duplicating the overlap between the prefix and suffix.
            let overlap = (MAX_COLLECTOR_LINE_BYTES * 2).saturating_sub(self.current_bytes);
            raw.extend(self.current.iter().skip(overlap));
        } else {
            raw.extend(&self.current);
        }
        // Keep multiline key markers until the complete excerpt is redacted.
        let line = String::from_utf8_lossy(&raw).into_owned();
        self.current.clear();
        self.current_prefix.clear();
        self.current_bytes = 0;
        if self.tail.len() >= OUTPUT_TAIL_LINES {
            self.tail.pop_front();
        }
        self.tail.push_back(line);
    }

    pub fn finish_excerpt(&mut self) -> String {
        if !self.current.is_empty() {
            self.finish_line();
        }
        let combined: Vec<String> = self.tail.iter().cloned().collect();
        format_terminal_output_excerpt(&combined, None, 0)
    }
}

pub type JournalStamp = Option<i64>;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS history_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO history_meta (id, revision) VALUES (1, 0);

CREATE TABLE IF NOT EXISTS command_history (
    id TEXT PRIMARY KEY NOT NULL,
    timestamp_ms INTEGER NOT NULL,
    duration_ms INTEGER,
    host_key TEXT NOT NULL,
    host_label TEXT NOT NULL,
    profile_id TEXT,
    cwd_hint TEXT,
    command TEXT NOT NULL,
    source TEXT NOT NULL,
    is_tui INTEGER NOT NULL DEFAULT 0,
    exit_code INTEGER,
    has_error_hint INTEGER NOT NULL DEFAULT 0,
    output_excerpt TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_command_history_ts
    ON command_history (timestamp_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_command_history_host_ts
    ON command_history (host_key, timestamp_ms DESC);
CREATE INDEX IF NOT EXISTS idx_command_history_err_ts
    ON command_history (has_error_hint, timestamp_ms DESC);
"#;

/// Bounded cross-process SQLite WAL journal (`command-history.db`, statically bundled via `rusqlite`).
#[derive(Clone, Debug)]
pub struct HistoryJournal(pub PathBuf);

impl HistoryJournal {
    pub fn db_path(&self) -> PathBuf {
        self.0.join("command-history.db")
    }

    fn legacy_jsonl_path(&self, age: usize) -> PathBuf {
        match age {
            0 => self.0.join("command-history.jsonl"),
            _ => self.0.join(format!("command-history.{age}.jsonl")),
        }
    }

    fn open_rw(&self) -> Result<Connection> {
        fs::create_dir_all(&self.0)?;
        let db_path = self.db_path();
        let newly_created = !db_path.exists();
        let mut conn = Connection::open(&db_path).context("打开本地命令历史 SQLite 数据库失败")?;
        conn.busy_timeout(Duration::from_millis(5000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.execute_batch(SCHEMA_SQL)?;
        if newly_created && self.legacy_jsonl_path(0).exists() {
            let _ = self.migrate_legacy_jsonl(&mut conn);
        }
        Ok(conn)
    }

    fn migrate_legacy_jsonl(&self, conn: &mut Connection) -> Result<()> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut imported = 0usize;
        for age in (0..=2).rev() {
            let file = match File::open(self.legacy_jsonl_path(age)) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => continue,
            };
            let mut reader = BufReader::new(file.take(LEGACY_JSONL_MAX_BYTES + 1));
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line)? != 0 {
                if line.ends_with(b"\n")
                    && let Ok(rec) = serde_json::from_slice::<CommandRecord>(&line)
                {
                    upsert_row(&tx, &rec)?;
                    imported += 1;
                }
                line.clear();
            }
        }
        if imported > 0 {
            tx.execute(
                "UPDATE history_meta SET revision = revision + 1 WHERE id = 1",
                [],
            )?;
            prune_excess(&tx, MAX_DB_RECORDS)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Lightweight O(1) revision stamp used by GUI to detect external `rshell-cli` appends.
    pub fn stamp(&self) -> JournalStamp {
        let db_path = self.db_path();
        if !db_path.exists() {
            return None;
        }
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let _ = conn.busy_timeout(Duration::from_millis(2000));
        conn.query_row(
            "SELECT revision FROM history_meta WHERE id = 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn append(&self, record: &CommandRecord) -> Result<()> {
        let _ = self.append_with_stamp_check(record, None)?;
        Ok(())
    }

    /// Upsert inside an `IMMEDIATE` SQLite WAL transaction while reporting whether another
    /// process (e.g. `rshell-cli`) committed changes since `expected_stamp`.
    pub fn append_with_stamp_check(
        &self,
        record: &CommandRecord,
        expected_stamp: JournalStamp,
    ) -> Result<(JournalStamp, bool)> {
        let mut conn = self.open_rw()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let pre_rev: i64 = tx
            .query_row(
                "SELECT revision FROM history_meta WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let external_changed = expected_stamp.is_some_and(|exp| exp != pre_rev);

        upsert_row(&tx, record)?;
        let new_rev = pre_rev.saturating_add(1);
        tx.execute(
            "UPDATE history_meta SET revision = ?1 WHERE id = 1",
            params![new_rev],
        )?;
        if new_rev % 64 == 0 {
            prune_excess(&tx, MAX_DB_RECORDS)?;
        }
        tx.commit()?;
        Ok((Some(new_rev), external_changed))
    }

    pub fn load(&self) -> Result<Vec<CommandRecord>> {
        let db_path = self.db_path();
        if !db_path.exists() && !self.legacy_jsonl_path(0).exists() {
            return Ok(Vec::new());
        }
        let conn = self.open_rw()?;
        let mut stmt = conn.prepare(
            "SELECT id, timestamp_ms, duration_ms, host_key, host_label, profile_id, cwd_hint,
                    command, source, is_tui, exit_code, has_error_hint, output_excerpt
             FROM command_history
             ORDER BY timestamp_ms DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![MAX_RECORDS as i64], |row| {
            let id_str: String = row.get(0)?;
            let profile_str: Option<String> = row.get(5)?;
            let duration_i64: Option<i64> = row.get(2)?;
            let source_str: String = row.get(8)?;
            let is_tui_i64: i64 = row.get(9)?;
            let has_err_i64: i64 = row.get(11)?;
            Ok(CommandRecord {
                id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
                timestamp_ms: row.get(1)?,
                duration_ms: duration_i64.and_then(|v| u64::try_from(v).ok()),
                host_key: row.get(3)?,
                host_label: row.get(4)?,
                profile_id: profile_str.and_then(|s| Uuid::parse_str(&s).ok()),
                cwd_hint: row.get(6)?,
                command: row.get(7)?,
                source: CommandSource::from_db_str(&source_str),
                is_tui: is_tui_i64 != 0,
                exit_code: row.get(10)?,
                has_error_hint: has_err_i64 != 0,
                output_excerpt: redact_output(&row.get::<_, String>(12)?),
            })
        })?;
        let mut out = Vec::new();
        for rec in rows {
            out.push(rec?);
        }
        Ok(out)
    }

    pub fn clear(&self) -> Result<()> {
        if !self.db_path().exists() {
            return Ok(());
        }
        let mut conn = self.open_rw()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM command_history", [])?;
        tx.execute(
            "UPDATE history_meta SET revision = revision + 1 WHERE id = 1",
            [],
        )?;
        tx.commit()?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }
}

fn upsert_row(tx: &rusqlite::Transaction<'_>, record: &CommandRecord) -> Result<()> {
    let command = redact_command(&record.command);
    let output_excerpt = redact_output(&record.output_excerpt);
    let duration_i64 = record.duration_ms.map(|v| v.min(i64::MAX as u64) as i64);
    tx.execute(
        "INSERT INTO command_history (
            id, timestamp_ms, duration_ms, host_key, host_label, profile_id, cwd_hint,
            command, source, is_tui, exit_code, has_error_hint, output_excerpt
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        ON CONFLICT(id) DO UPDATE SET
            duration_ms = excluded.duration_ms,
            cwd_hint = COALESCE(excluded.cwd_hint, command_history.cwd_hint),
            command = excluded.command,
            is_tui = excluded.is_tui,
            exit_code = excluded.exit_code,
            has_error_hint = CASE WHEN excluded.has_error_hint != 0 THEN 1 ELSE command_history.has_error_hint END,
            output_excerpt = excluded.output_excerpt",
        params![
            record.id.to_string(),
            record.timestamp_ms,
            duration_i64,
            &record.host_key,
            &record.host_label,
            record.profile_id.map(|id| id.to_string()),
            record.cwd_hint.as_deref(),
            command,
            record.source.as_db_str(),
            i64::from(record.is_tui),
            record.exit_code,
            i64::from(record.has_error_hint),
            output_excerpt,
        ],
    )?;
    Ok(())
}

fn prune_excess(tx: &rusqlite::Transaction<'_>, max_rows: usize) -> Result<()> {
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM command_history", [], |r| r.get(0))?;
    if count as usize > max_rows {
        tx.execute(
            "DELETE FROM command_history
             WHERE id NOT IN (
                 SELECT id FROM command_history
                 ORDER BY timestamp_ms DESC, id DESC
                 LIMIT ?1
             )",
            params![max_rows as i64],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_stripping_handles_tab_completed_baseline_and_common_prompts() {
        let (cmd, cwd) = extract_command_from_line(
            "root@prod-web-01:/etc/nginx# systemctl status nginx.service",
            Some("root@prod-web-01:/etc/nginx# "),
        );
        assert_eq!(cmd, "systemctl status nginx.service");
        assert_eq!(cwd.as_deref(), Some("/etc/nginx"));

        let (ps_cmd, ps_cwd) =
            extract_command_from_line(r"PS D:\work\rshell> cargo test -p rshell-core", None);
        assert_eq!(ps_cmd, "cargo test -p rshell-core");
        assert_eq!(ps_cwd.as_deref(), Some(r"D:\work\rshell"));

        let (empty, _) = extract_command_from_line("root@web:~#", Some("root@web:~# "));
        assert!(empty.is_empty());
    }

    #[test]
    fn secret_prompts_vi_commands_and_confirmations_are_filtered() {
        assert!(is_secret_prompt("[sudo] password for ops: "));
        assert!(is_secret_prompt(
            "Enter passphrase for key '/home/ops/.ssh/id_ed25519':"
        ));
        assert!(is_secret_prompt("请输入口令："));
        assert!(!is_secret_prompt("root@prod-web-01:/etc/passwd# "));

        let settings = CommandHistorySettings::default();
        let compiled = settings.compile_ignore_rules().unwrap();
        assert!(should_ignore_command(":wq", None, &compiled));
        assert!(should_ignore_command(":q!", None, &compiled));
        assert!(should_ignore_command("clear", None, &compiled));
        assert!(should_ignore_command(
            "y",
            Some("Do you want to continue? [Y/n] "),
            &compiled
        ));
        assert!(!should_ignore_command(
            "vim /etc/nginx/nginx.conf",
            Some("root@web:~# "),
            &compiled
        ));
    }

    #[test]
    fn redaction_masks_credentials_without_destroying_normal_urls_or_paths() {
        assert_eq!(
            redact_command("curl -s http://127.0.0.1:8080/health"),
            "curl -s http://127.0.0.1:8080/health"
        );
        assert_eq!(
            redact_command("cat /etc/passwd | grep root"),
            "cat /etc/passwd | grep root"
        );
        assert_eq!(
            redact_command("curl -u admin:S3cr3t! https://user:pw123@api.example.com/v1"),
            "curl -u [已遮盖] https://[已遮盖]@api.example.com/v1"
        );
        assert_eq!(
            redact_command("sshpass -p MyPass123 ssh root@10.0.0.1"),
            "sshpass -p [已遮盖] ssh root@10.0.0.1"
        );
        assert_eq!(
            redact_command("mysql -uroot -pTopSecret99 -h 127.0.0.1"),
            "mysql -uroot -p[已遮盖] -h 127.0.0.1"
        );
        assert_eq!(
            redact_command(
                "export OPENAI_API_KEY=sk-1234567890abcdefghijklmnop MY_DB_PASSWORD=plain123"
            ),
            "export OPENAI_API_KEY=[已遮盖] MY_DB_PASSWORD=[已遮盖]"
        );
        assert_eq!(
            redact_command("echo ghp_1234567890abcdefghij123456"),
            "echo [已遮盖令牌]"
        );
        assert_eq!(
            redact_command("kubectl --token my-k8s-secret get pods"),
            "kubectl --token [已遮盖] get pods"
        );
        assert_eq!(
            redact_command("docker login -u ops -p DockerPass99 registry.local"),
            "docker login -u ops -p [已遮盖] registry.local"
        );
        assert_eq!(
            redact_command("journalctl -u nginx -n 20"),
            "journalctl -u nginx -n 20"
        );
        let pem =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabcdef12345\n-----END OPENSSH PRIVATE KEY-----";
        assert!(!redact_output(pem).contains("abcdef12345"));

        // Verify multiline private keys remain redacted in collected output.
        let mut collector = BoundedLineCollector::new();
        for i in 1..=20 {
            collector.push_bytes(format!("header-{i}\n").as_bytes());
        }
        collector.push_bytes(b"-----BEGIN RSA PRIVATE KEY-----\n");
        for i in 1..=30 {
            collector.push_bytes(format!("MIIEowIBAAKCAQEAsecretbody{i}\n").as_bytes());
        }
        collector.push_bytes(b"-----END RSA PRIVATE KEY-----\n");
        let truncated_pem = collector.finish_excerpt();
        assert!(!truncated_pem.contains("secretbody"));
        assert!(truncated_pem.contains("header-1"));
    }

    #[test]
    fn sqlite_journal_upserts_detects_external_revision_migrates_legacy_and_prunes() {
        let dir = tempfile::tempdir().unwrap();
        let journal = HistoryJournal(dir.path().to_path_buf());
        let id = Uuid::new_v4();
        let mut rec = CommandRecord {
            id,
            timestamp_ms: 1_700_000_000_000,
            duration_ms: None,
            host_key: "ssh:root@10.0.1.12:22".into(),
            host_label: "prod-web-01".into(),
            profile_id: None,
            cwd_hint: Some("/etc/nginx".into()),
            command: "nginx -t".into(),
            source: CommandSource::Mcp,
            is_tui: false,
            exit_code: None,
            has_error_hint: false,
            output_excerpt: String::new(),
        };
        let (stamp1, ext1) = journal.append_with_stamp_check(&rec, None).unwrap();
        assert!(!ext1);
        assert_eq!(stamp1, Some(1));

        // Simulate external `rshell-cli` commit advancing revision without GUI knowing.
        let cli_rec = CommandRecord {
            id: Uuid::new_v4(),
            timestamp_ms: 1_700_000_005_000,
            duration_ms: Some(240),
            host_key: "ssh:root@10.0.2.20:22".into(),
            host_label: "prod-db-01".into(),
            profile_id: None,
            cwd_hint: None,
            command: "systemctl status postgresql".into(),
            source: CommandSource::Cli,
            is_tui: false,
            exit_code: Some(3),
            has_error_hint: detect_error_hint("Active: failed", Some(3)),
            output_excerpt: "Active: failed".into(),
        };
        journal.append(&cli_rec).unwrap();

        // GUI appends output update with stale `stamp1` -> detects `external_changed == true`!
        rec.duration_ms = Some(115);
        rec.output_excerpt = "nginx: [emerg] unknown directive".into();
        rec.has_error_hint = detect_error_hint(&rec.output_excerpt, rec.exit_code);
        let (stamp3, ext3) = journal.append_with_stamp_check(&rec, stamp1).unwrap();
        assert!(ext3);
        assert_eq!(stamp3, Some(3));
        assert_eq!(journal.stamp(), Some(3));

        let loaded = journal.load().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].source, CommandSource::Cli);
        assert_eq!(loaded[0].exit_code, Some(3));
        assert!(loaded[0].has_error_hint);
        assert_eq!(loaded[1].id, id);
        assert_eq!(loaded[1].source, CommandSource::Mcp);
        assert_eq!(loaded[1].duration_ms, Some(115));
        assert!(loaded[1].has_error_hint);
        assert!(loaded[1].output_excerpt.contains("[emerg]"));

        // Verify bounded pruning keeps only newest rows.
        {
            let mut conn = journal.open_rw().unwrap();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            prune_excess(&tx, 1).unwrap();
            tx.commit().unwrap();
        }
        let pruned = journal.load().unwrap();
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].source, CommandSource::Cli);

        // Verify clear removes all rows and bumps revision.
        journal.clear().unwrap();
        assert!(journal.load().unwrap().is_empty());
        assert_eq!(journal.stamp(), Some(4));
    }

    #[test]
    fn bounded_line_collector_keeps_last_1000_characters() {
        let mut collector = BoundedLineCollector::new();
        let output = (1..=1500).map(|i| format!("行-{i}\n")).collect::<String>();
        for chunk in output.as_bytes().chunks(7) {
            collector.push_bytes(chunk);
        }
        let expected = output
            .trim_end()
            .chars()
            .rev()
            .take(1000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>();
        assert_eq!(collector.finish_excerpt(), expected);
        assert_eq!(collector.finish_excerpt().chars().count(), 1000);

        let long_line = format!("{}结尾", "长".repeat(5000));
        let mut collector = BoundedLineCollector::new();
        for chunk in long_line.as_bytes().chunks(11) {
            collector.push_bytes(chunk);
        }
        let expected = format!("{}结尾", "长".repeat(998));
        assert_eq!(collector.finish_excerpt(), expected);
    }
}
