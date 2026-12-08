use crate::{
    app::{App, Tab},
    composer_icons::{self, Icon},
    dock_layout::DockItem,
    i18n::{is_en, tr},
};
use eframe::egui::{self, Color32, RichText};
use rshell_core::{
    cmd_history::{
        CommandHistorySettings, CommandRecord, CommandSource, CompiledIgnoreRules, HistoryJournal,
        JournalStamp, OUTPUT_HEAD_LINES, OUTPUT_TAIL_LINES, detect_error_hint, display_duration_ms,
        display_relative_age, display_timestamp_ms, extract_command_from_line,
        format_terminal_output_excerpt, host_identity, is_secret_prompt, now_timestamp_ms,
        redact_command, should_ignore_command,
    },
    store::Action,
};
use rshell_terminal::TermMode;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use uuid::Uuid;

const OUTPUT_QUIET_WINDOW: Duration = Duration::from_millis(400);
const OUTPUT_MAX_WAIT: Duration = Duration::from_secs(8);
const EXTERNAL_POLL_INTERVAL: Duration = Duration::from_millis(2500);
const MAX_EMITTED_PER_FRAME: usize = 64;

type DiskTask = Box<dyn FnOnce(&HistoryJournal, &mut JournalStamp) + Send>;
type LoadResult = Result<(Vec<CommandRecord>, JournalStamp), String>;
type WriteAckResult = Result<(JournalStamp, bool), String>;

pub struct OutputUpdate {
    pub id: Uuid,
    pub duration_ms: Option<u64>,
    pub is_tui: bool,
    pub has_error_hint: bool,
    pub excerpt: String,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub enum HostFilter {
    #[default]
    All,
    CurrentTab,
    Specific(String),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SourceFilter {
    #[default]
    All,
    ManualOrPaste,
    Cli,
    Mcp,
    Ai,
}

impl SourceFilter {
    fn matches(self, src: CommandSource) -> bool {
        match self {
            Self::All => true,
            Self::ManualOrPaste => matches!(src, CommandSource::Manual | CommandSource::Paste),
            Self::Cli => src == CommandSource::Cli,
            Self::Mcp => src == CommandSource::Mcp,
            Self::Ai => src == CommandSource::Ai,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => tr("全部来源"),
            Self::ManualOrPaste => tr("手动 / 粘贴"),
            Self::Cli => "CLI",
            Self::Mcp => "MCP",
            Self::Ai => "AI",
        }
    }
}

pub struct PendingOutputCapture {
    pub record_id: Uuid,
    pub submitted_at: Instant,
    pub old_history_size: usize,
    pub old_end_line: i32,
    pub anchor_text: String,
    pub entered_alt_screen: bool,
    pub last_sig: (usize, i32, usize),
    pub last_change: Instant,
    pub saw_output_change: bool,
}

#[derive(Clone)]
pub struct CapturePolicy {
    pub enabled: bool,
    pub capture_output: bool,
    pub ignore_alt_screen: bool,
    pub compiled_ignore: Arc<CompiledIgnoreRules>,
}

impl Default for CapturePolicy {
    fn default() -> Self {
        let settings = CommandHistorySettings::default();
        let compiled = settings.compile_ignore_rules().unwrap_or_default();
        Self {
            enabled: settings.enabled,
            capture_output: settings.capture_output,
            ignore_alt_screen: settings.ignore_alt_screen,
            compiled_ignore: Arc::new(compiled),
        }
    }
}

#[derive(Default)]
pub struct TabCaptureTracker {
    pub policy: CapturePolicy,
    pub prompt_baseline: Option<(i32, String)>,
    pub before_keys: Option<(i32, usize, String)>,
    pub printable_keystrokes: usize,
    pub line_interacted: bool,
    pub saw_paste: bool,
    pub suppress_raw_enter: usize,
    pub last_known_alt_screen: bool,
    pub pending_output: Option<PendingOutputCapture>,
    pub emitted: Vec<CommandRecord>,
    pub updated: Vec<OutputUpdate>,
}

impl TabCaptureTracker {
    fn reset_line_state(&mut self) {
        self.printable_keystrokes = 0;
        self.line_interacted = false;
        self.saw_paste = false;
        self.prompt_baseline = None;
        self.before_keys = None;
    }
}

pub struct State {
    dir: PathBuf,
    disk: mpsc::SyncSender<DiskTask>,
    load_job: Option<oneshot::Receiver<LoadResult>>,
    stamp_job: Option<oneshot::Receiver<bool>>,
    write_ack: Vec<oneshot::Receiver<WriteAckResult>>,
    clear_job: Option<oneshot::Receiver<Result<(), String>>>,
    pub records: Vec<CommandRecord>,
    pub error: String,
    pub query: String,
    pub host_filter: HostFilter,
    pub source_filter: SourceFilter,
    pub errors_only: bool,
    pub timeline_mode: bool,
    pub selected_id: Option<Uuid>,
    pub focus_search: bool,
    pub window_open: bool,
    pub confirm_clear: bool,
    pub patterns_draft: Option<String>,
    pub patterns_error: String,
    cached_policy_source: Option<CommandHistorySettings>,
    cached_policy: CapturePolicy,
    last_stamp: JournalStamp,
    was_panel_visible: bool,
    last_external_poll: Instant,
}

impl State {
    pub fn new(dir: PathBuf, ctx: &egui::Context) -> anyhow::Result<Self> {
        let dir = std::path::absolute(dir)?;
        let (disk, rx) = mpsc::sync_channel::<DiskTask>(128);
        let wake = ctx.clone();
        let folder = dir.clone();
        std::thread::Builder::new()
            .name("rshell-cmd-history".into())
            .spawn(move || {
                let journal = HistoryJournal(folder);
                let mut worker_stamp: JournalStamp = None;
                while let Ok(task) = rx.recv() {
                    task(&journal, &mut worker_stamp);
                    wake.request_repaint();
                }
            })?;
        let mut state = Self {
            dir,
            disk,
            load_job: None,
            stamp_job: None,
            write_ack: Vec::new(),
            clear_job: None,
            records: Vec::new(),
            error: String::new(),
            query: String::new(),
            host_filter: HostFilter::All,
            source_filter: SourceFilter::All,
            errors_only: false,
            timeline_mode: false,
            selected_id: None,
            focus_search: false,
            window_open: false,
            confirm_clear: false,
            patterns_draft: None,
            patterns_error: String::new(),
            cached_policy_source: None,
            cached_policy: CapturePolicy::default(),
            last_stamp: None,
            was_panel_visible: false,
            last_external_poll: Instant::now(),
        };
        state.trigger_load();
        Ok(state)
    }

    pub fn trigger_load(&mut self) {
        if self.load_job.is_some() {
            return;
        }
        let (tx, rx) = oneshot::channel();
        let task: DiskTask = Box::new(move |journal, worker_stamp| {
            let res = journal
                .load()
                .map(|records| {
                    let s = journal.stamp();
                    *worker_stamp = s;
                    (records, s)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        if self.disk.try_send(task).is_ok() {
            self.load_job = Some(rx);
        }
    }

    fn enqueue_append(&mut self, record: CommandRecord) {
        let (tx, rx) = oneshot::channel();
        let task: DiskTask = Box::new(move |journal, worker_stamp| {
            let res = journal
                .append_with_stamp_check(&record, *worker_stamp)
                .map(|(new_stamp, ext_changed)| {
                    *worker_stamp = new_stamp;
                    (new_stamp, ext_changed)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        if self.disk.try_send(task).is_ok() {
            if self.write_ack.len() < 128 {
                self.write_ack.push(rx);
            }
        } else {
            self.error = tr("历史记录后台写入队列繁忙").into();
        }
    }

    pub fn trigger_clear(&mut self) {
        let (tx, rx) = oneshot::channel();
        let task: DiskTask = Box::new(move |journal, worker_stamp| {
            let res = journal.clear().map_err(|e| e.to_string());
            if res.is_ok() {
                *worker_stamp = None;
            }
            let _ = tx.send(res);
        });
        if self.disk.try_send(task).is_ok() {
            self.clear_job = Some(rx);
        }
    }

    pub fn upsert_and_persist(&mut self, mut record: CommandRecord) {
        record.command = redact_command(&record.command);
        if let Some(existing) = self.records.iter_mut().find(|r| r.id == record.id) {
            *existing = record.clone();
        } else {
            self.records.insert(0, record.clone());
            if self.records.len() > rshell_core::cmd_history::MAX_RECORDS {
                self.records.truncate(rshell_core::cmd_history::MAX_RECORDS);
            }
        }
        self.enqueue_append(record);
    }

    pub fn apply_output_update(
        &mut self,
        id: Uuid,
        duration_ms: Option<u64>,
        is_tui: bool,
        has_error_hint: bool,
        output_excerpt: String,
    ) {
        if let Some(existing) = self.records.iter_mut().find(|r| r.id == id) {
            existing.duration_ms = duration_ms;
            existing.is_tui = is_tui;
            existing.has_error_hint |= has_error_hint;
            existing.output_excerpt = output_excerpt;
            let updated = existing.clone();
            self.enqueue_append(updated);
        }
    }

    pub fn policy_for(&mut self, settings: &CommandHistorySettings) -> CapturePolicy {
        if self.cached_policy_source.as_ref() != Some(settings) {
            let compiled = settings.compile_ignore_rules().unwrap_or_default();
            self.cached_policy = CapturePolicy {
                enabled: settings.enabled,
                capture_output: settings.capture_output,
                ignore_alt_screen: settings.ignore_alt_screen,
                compiled_ignore: Arc::new(compiled),
            };
            self.cached_policy_source = Some(settings.clone());
        }
        self.cached_policy.clone()
    }

    fn poll_disk(&mut self, panel_visible: bool) {
        let just_opened = panel_visible && !self.was_panel_visible;
        self.was_panel_visible = panel_visible;

        let mut external_detected = false;
        self.write_ack.retain_mut(|rx| match rx.try_recv() {
            Ok(Ok((stamp, ext_changed))) => {
                self.last_stamp = stamp;
                external_detected |= ext_changed;
                false
            }
            Ok(Err(err)) => {
                self.error = err;
                false
            }
            Err(oneshot::error::TryRecvError::Empty) => true,
            Err(oneshot::error::TryRecvError::Closed) => false,
        });
        if external_detected {
            self.trigger_load();
        }

        if let Some(rx) = &mut self.clear_job {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    self.records.clear();
                    self.selected_id = None;
                    self.last_stamp = None;
                    self.error.clear();
                    self.clear_job = None;
                }
                Ok(Err(err)) => {
                    self.error = err;
                    self.clear_job = None;
                }
                Err(oneshot::error::TryRecvError::Closed) => self.clear_job = None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &mut self.load_job {
            match rx.try_recv() {
                Ok(Ok((loaded, stamp))) => {
                    self.last_stamp = stamp;
                    // Merge so freshly emitted in-memory records aren't lost during reload.
                    for item in loaded {
                        if !self.records.iter().any(|r| r.id == item.id) {
                            self.records.push(item);
                        }
                    }
                    self.records
                        .sort_unstable_by_key(|r| (std::cmp::Reverse(r.timestamp_ms), r.id));
                    self.records.truncate(rshell_core::cmd_history::MAX_RECORDS);
                    self.load_job = None;
                }
                Ok(Err(err)) => {
                    self.error = err;
                    self.load_job = None;
                }
                Err(oneshot::error::TryRecvError::Closed) => self.load_job = None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &mut self.stamp_job {
            match rx.try_recv() {
                Ok(changed) => {
                    self.stamp_job = None;
                    if changed && self.write_ack.is_empty() {
                        self.trigger_load();
                    }
                }
                Err(oneshot::error::TryRecvError::Closed) => self.stamp_job = None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }

        // Detect external `rshell-cli` appends without blocking UI thread.
        if (just_opened
            || (panel_visible && self.last_external_poll.elapsed() >= EXTERNAL_POLL_INTERVAL))
            && self.load_job.is_none()
            && self.stamp_job.is_none()
            && self.write_ack.is_empty()
        {
            self.last_external_poll = Instant::now();
            let _ = &self.dir;
            let (tx, rx) = oneshot::channel();
            let task: DiskTask = Box::new(move |journal, worker_stamp| {
                let current = journal.stamp();
                let _ = tx.send(current != *worker_stamp);
            });
            if self.disk.try_send(task).is_ok() {
                self.stamp_job = Some(rx);
            }
        }
    }
}

impl Tab {
    pub fn history_host_identity(&self) -> (String, String, Option<Uuid>) {
        let js_label = self
            .jumpserver
            .as_ref()
            .map(|r| r.asset.name.as_str())
            .filter(|s| !s.trim().is_empty());
        let (mut key, mut label) = host_identity(&self.profile, self.local, js_label);
        if self.local && !self.title.trim().is_empty() {
            label = self.title.trim().to_string();
            key = format!("local:{}", label.to_ascii_lowercase());
        }
        let profile_id = (!self.local && self.jumpserver.is_none()).then_some(self.profile.id);
        (key, label, profile_id)
    }

    pub fn mark_paste_input(&mut self) {
        self.capture.saw_paste = true;
    }

    /// Submit a known programmatic command (MCP / AI / Agent) and record it cleanly.
    pub fn submit_programmatic_command(&mut self, command: &str, source: CommandSource) {
        let trimmed = command.trim();
        if self.connected
            && !self.profile.tunnel_only
            && self.capture.policy.enabled
            && !trimmed.is_empty()
        {
            let snap = self
                .terminal
                .try_lock()
                .ok()
                .map(|t| t.cursor_line_snapshot());
            if let Some(ref s) = snap {
                self.flush_pending_output_with_terminal_locked_snap(s);
            }
            let alt = snap
                .as_ref()
                .map_or(self.capture.last_known_alt_screen, |s| {
                    s.mode.contains(TermMode::ALT_SCREEN)
                });
            if !(self.capture.policy.ignore_alt_screen && alt)
                && !should_ignore_command(trimmed, None, &self.capture.policy.compiled_ignore)
            {
                let (host_key, host_label, profile_id) = self.history_host_identity();
                let cwd_hint = snap.as_ref().and_then(|s| {
                    rshell_core::cmd_history::extract_cwd_from_prompt(&s.prefix_before_cursor)
                });
                let id = Uuid::new_v4();
                let redacted = redact_command(trimmed);
                if self.capture.emitted.len() < MAX_EMITTED_PER_FRAME {
                    self.capture.emitted.push(CommandRecord {
                        id,
                        timestamp_ms: now_timestamp_ms(),
                        duration_ms: None,
                        host_key,
                        host_label,
                        profile_id,
                        cwd_hint,
                        command: redacted,
                        source,
                        is_tui: false,
                        exit_code: None,
                        has_error_hint: false,
                        output_excerpt: String::new(),
                    });
                }
                if self.capture.policy.capture_output
                    && let Some(s) = snap
                {
                    let anchor = format!("{}{trimmed}", s.prefix_before_cursor);
                    self.capture.pending_output = Some(PendingOutputCapture {
                        record_id: id,
                        submitted_at: Instant::now(),
                        old_history_size: s.history_size,
                        old_end_line: s.end_line,
                        anchor_text: anchor,
                        entered_alt_screen: false,
                        last_sig: (s.history_size, s.cursor_line, s.cursor_col),
                        last_change: Instant::now(),
                        saw_output_change: false,
                    });
                }
            }
            self.capture.reset_line_state();
            self.capture.suppress_raw_enter = self.capture.suppress_raw_enter.saturating_add(1);
        }
        let mut bytes = command.as_bytes().to_vec();
        bytes.push(b'\r');
        self.input(bytes);
    }

    fn flush_pending_output_with_terminal_locked_snap(
        &mut self,
        _snap: &rshell_terminal::CursorLineSnapshot,
    ) {
        let Some(pending) = self.capture.pending_output.take() else {
            return;
        };
        let Ok(terminal) = self.terminal.try_lock() else {
            return;
        };
        let duration_ms = Some(pending.submitted_at.elapsed().as_millis() as u64);
        if pending.entered_alt_screen || terminal.is_alt_screen() {
            let secs = pending.submitted_at.elapsed().as_secs_f32();
            let note = if is_en() {
                format!(
                    "[TUI / alternate screen session · {secs:.1}s, internal keystrokes omitted]"
                )
            } else {
                format!("[TUI / 备用屏幕交互会话 · 停留 {secs:.1}s，内部编辑按键未记录]")
            };
            self.capture.updated.push(OutputUpdate {
                id: pending.record_id,
                duration_ms,
                is_tui: true,
                has_error_hint: false,
                excerpt: note,
            });
            return;
        }
        let slice = terminal.extract_output_since(
            pending.old_history_size,
            pending.old_end_line,
            &pending.anchor_text,
            OUTPUT_HEAD_LINES,
            OUTPUT_TAIL_LINES,
        );
        let excerpt = format_terminal_output_excerpt(
            &slice.completed_lines,
            slice.active_cursor_line.as_deref(),
            slice.omitted_lines,
        );
        let has_err = detect_error_hint(&excerpt, None);
        self.capture.updated.push(OutputUpdate {
            id: pending.record_id,
            duration_ms,
            is_tui: false,
            has_error_hint: has_err,
            excerpt,
        });
    }

    pub(crate) fn observe_input_before_send(&mut self, bytes: &[u8]) {
        if !self.connected
            || self.profile.tunnel_only
            || !self.capture.policy.enabled
            || bytes.is_empty()
        {
            return;
        }
        if self.capture.suppress_raw_enter > 0 && bytes.iter().any(|b| matches!(*b, b'\r' | b'\n'))
        {
            self.capture.suppress_raw_enter -= 1;
            return;
        }
        // Ignore mouse tracking sequences (`\x1b[<...` or `\x1b[M...`).
        if bytes.starts_with(b"\x1b[<") || bytes.starts_with(b"\x1b[M") {
            return;
        }
        // Ctrl+C (0x03) or Ctrl+U (0x15) aborts current line input.
        if bytes == [3] || bytes == [21] {
            self.capture.reset_line_state();
            return;
        }

        // Bracketed paste (`\x1b[200~...\x1b[201~`) delivers literal characters (including `\n`)
        // into the remote line editor without acting as an immediate Enter submit.
        let bracketed_payload = bytes
            .strip_prefix(b"\x1b[200~")
            .and_then(|rest| rest.strip_suffix(b"\x1b[201~"));
        let has_submit =
            bracketed_payload.is_none() && bytes.iter().any(|b| matches!(*b, b'\r' | b'\n'));

        let snap = self
            .terminal
            .try_lock()
            .ok()
            .map(|t| t.cursor_line_snapshot());
        if let Some(ref s) = snap {
            self.capture.last_known_alt_screen = s.mode.contains(TermMode::ALT_SCREEN);
        }

        // Layer 1 Gate: TermMode::ALT_SCREEN (vim / nano / less / htop / tmux).
        if self.capture.policy.ignore_alt_screen && self.capture.last_known_alt_screen {
            self.capture.reset_line_state();
            return;
        }

        if !has_submit {
            // Lock initial prompt baseline BEFORE any key (including ArrowUp history recall or paste)
            // echoes new characters onto the line!
            if !self.capture.line_interacted
                && let Some(ref s) = snap
            {
                if self.capture.prompt_baseline.is_none() {
                    self.capture.prompt_baseline =
                        Some((s.start_line, s.prefix_before_cursor.clone()));
                }
                if self.capture.before_keys.is_none() {
                    self.capture.before_keys =
                        Some((s.cursor_line, s.cursor_col, s.full_text.clone()));
                }
                self.capture.line_interacted = true;
            }
            if let Some(payload) = bracketed_payload {
                self.capture.saw_paste = true;
                let printable = payload.iter().filter(|&&b| b >= 0x20 || b == b'\t').count();
                self.capture.printable_keystrokes =
                    self.capture.printable_keystrokes.saturating_add(printable);
            } else if !bytes.starts_with(b"\x1b") {
                for &b in bytes {
                    if b >= 0x20 || b == b'\t' {
                        self.capture.printable_keystrokes =
                            self.capture.printable_keystrokes.saturating_add(1);
                    }
                }
            }
            return;
        }

        // Submit (`\r` or `\n`) detected on primary screen!
        let Some(s) = snap else {
            // Never record unverified input when terminal lock is contended, preventing secret leaks.
            self.capture.reset_line_state();
            return;
        };

        // Layer 2 Gate (ALWAYS runs BEFORE any paste or manual branch!): Password / No-Echo Guard.
        if is_secret_prompt(&s.prefix_before_cursor) || is_secret_prompt(&s.full_text) {
            self.capture.reset_line_state();
            return;
        }
        if self.capture.printable_keystrokes > 0
            && let Some((before_line, before_col, ref before_text)) = self.capture.before_keys
            && s.cursor_line == before_line
            && s.cursor_col == before_col
            && &s.full_text == before_text
        {
            // User typed printable keys, yet terminal neither moved cursor nor echoed characters (PTY ECHO off).
            self.capture.reset_line_state();
            return;
        }

        self.flush_pending_output_with_terminal_locked_snap(&s);

        let baseline_str = self
            .capture
            .prompt_baseline
            .as_ref()
            .filter(|(line, prefix)| *line == s.start_line || s.full_text.starts_with(prefix))
            .map(|(_, prefix)| prefix.as_str());

        // Multi-line paste without bracketed paste sends lines concatenated with `\r`.
        // Guarded above against secret prompts; combine pasted lines into one Paste record
        // rather than blindly recording subsequent lines that might feed interactive stdin.
        if self.capture.saw_paste && bytes.len() > 1 {
            let text = String::from_utf8_lossy(bytes);
            let mut valid_lines = Vec::new();
            for raw_line in text.split(['\r', '\n']) {
                let trimmed = raw_line.trim();
                if !trimmed.is_empty() {
                    valid_lines.push(trimmed);
                }
            }
            let combined = valid_lines.join("\n");
            if !should_ignore_command(
                &combined,
                baseline_str,
                &self.capture.policy.compiled_ignore,
            ) && self.capture.emitted.len() < MAX_EMITTED_PER_FRAME
            {
                let (host_key, host_label, profile_id) = self.history_host_identity();
                let id = Uuid::new_v4();
                self.capture.emitted.push(CommandRecord {
                    id,
                    timestamp_ms: now_timestamp_ms(),
                    duration_ms: None,
                    host_key,
                    host_label,
                    profile_id,
                    cwd_hint: baseline_str
                        .and_then(rshell_core::cmd_history::extract_cwd_from_prompt),
                    command: redact_command(&combined),
                    source: CommandSource::Paste,
                    is_tui: false,
                    exit_code: None,
                    has_error_hint: false,
                    output_excerpt: String::new(),
                });
                if self.capture.policy.capture_output {
                    let first = valid_lines.first().copied().unwrap_or("");
                    let anchor = format!("{}{first}", s.prefix_before_cursor);
                    self.capture.pending_output = Some(PendingOutputCapture {
                        record_id: id,
                        submitted_at: Instant::now(),
                        old_history_size: s.history_size,
                        old_end_line: s.end_line,
                        anchor_text: anchor,
                        entered_alt_screen: false,
                        last_sig: (s.history_size, s.cursor_line, s.cursor_col),
                        last_change: Instant::now(),
                        saw_output_change: false,
                    });
                }
            }
            self.capture.reset_line_state();
            return;
        }

        let (cmd, cwd_hint) = extract_command_from_line(&s.full_text, baseline_str);

        // Layer 3 Gate: Noise / interactive confirmation / ignore regexes.
        if should_ignore_command(&cmd, baseline_str, &self.capture.policy.compiled_ignore) {
            self.capture.reset_line_state();
            return;
        }

        // Layer 4: Redact & emit record + bind cursor anchor for output snapshot.
        let source = if self.capture.saw_paste {
            CommandSource::Paste
        } else {
            CommandSource::Manual
        };
        let (host_key, host_label, profile_id) = self.history_host_identity();
        let id = Uuid::new_v4();
        if self.capture.emitted.len() < MAX_EMITTED_PER_FRAME {
            self.capture.emitted.push(CommandRecord {
                id,
                timestamp_ms: now_timestamp_ms(),
                duration_ms: None,
                host_key,
                host_label,
                profile_id,
                cwd_hint,
                command: redact_command(&cmd),
                source,
                is_tui: false,
                exit_code: None,
                has_error_hint: false,
                output_excerpt: String::new(),
            });
        }
        if self.capture.policy.capture_output {
            self.capture.pending_output = Some(PendingOutputCapture {
                record_id: id,
                submitted_at: Instant::now(),
                old_history_size: s.history_size,
                old_end_line: s.end_line,
                anchor_text: s.full_text.clone(),
                entered_alt_screen: false,
                last_sig: (s.history_size, s.cursor_line, s.cursor_col),
                last_change: Instant::now(),
                saw_output_change: false,
            });
        }
        self.capture.reset_line_state();
    }
}

impl App {
    pub(super) fn tick_command_history(&mut self, ctx: &egui::Context) {
        let panel_visible =
            self.cmd_history.window_open || self.dock.is_visible(DockItem::CommandHistory);
        self.cmd_history.poll_disk(panel_visible);

        let policy = self.cmd_history.policy_for(&self.config.command_history);
        let now = Instant::now();

        for tab in &mut self.tabs {
            tab.capture.policy = policy.clone();

            for record in tab.capture.emitted.drain(..) {
                self.cmd_history.upsert_and_persist(record);
            }

            let snap = tab
                .terminal
                .try_lock()
                .ok()
                .map(|t| t.cursor_line_snapshot());

            if let Some(ref s) = snap {
                let is_alt = s.mode.contains(TermMode::ALT_SCREEN);
                tab.capture.last_known_alt_screen = is_alt;

                if !is_alt && !tab.capture.line_interacted && tab.capture.printable_keystrokes == 0
                {
                    tab.capture.prompt_baseline =
                        Some((s.start_line, s.prefix_before_cursor.clone()));
                    tab.capture.before_keys =
                        Some((s.cursor_line, s.cursor_col, s.full_text.clone()));
                }

                let mut should_settle = false;
                if let Some(pending) = &mut tab.capture.pending_output {
                    if is_alt {
                        pending.entered_alt_screen = true;
                        pending.last_change = now;
                    } else if pending.entered_alt_screen {
                        // Exited vim / TUI back to primary screen -> settle immediately.
                        should_settle = true;
                    } else {
                        let sig = (s.history_size, s.cursor_line, s.cursor_col);
                        if sig != pending.last_sig {
                            pending.last_sig = sig;
                            pending.last_change = now;
                            pending.saw_output_change = true;
                            ctx.request_repaint_after(
                                OUTPUT_QUIET_WINDOW + Duration::from_millis(30),
                            );
                        }
                        if (pending.saw_output_change
                            && now.duration_since(pending.last_change) >= OUTPUT_QUIET_WINDOW)
                            || now.duration_since(pending.submitted_at) >= OUTPUT_MAX_WAIT
                            || !tab.connected
                        {
                            should_settle = true;
                        }
                    }
                }
                if should_settle {
                    tab.flush_pending_output_with_terminal_locked_snap(s);
                }
            } else if !tab.connected
                && let Some(pending) = tab.capture.pending_output.take()
            {
                let _ = pending;
            }

            for upd in tab.capture.updated.drain(..) {
                self.cmd_history.apply_output_update(
                    upd.id,
                    upd.duration_ms,
                    upd.is_tui,
                    upd.has_error_hint,
                    upd.excerpt,
                );
            }
        }
    }

    pub(super) fn open_and_focus_command_history(&mut self) {
        if self.dock.is_visible(DockItem::CommandHistory) {
            self.dock.ensure_tool_visible(DockItem::CommandHistory);
            self.ai_maximized = false;
            for tab in &mut self.tabs {
                tab.focus = false;
            }
        } else {
            // Default to standalone popup window so it never crowds or distorts terminal panes.
            self.dock.remove_item(DockItem::CommandHistory);
            self.cmd_history.window_open = true;
        }
        self.cmd_history.focus_search = true;
    }

    pub(super) fn toggle_command_history_window(&mut self) {
        if self.dock.is_visible(DockItem::CommandHistory) {
            self.dock.remove_item(DockItem::CommandHistory);
            self.cmd_history.window_open = false;
        } else {
            self.cmd_history.window_open = !self.cmd_history.window_open;
            if self.cmd_history.window_open {
                self.cmd_history.focus_search = true;
            }
        }
    }

    pub(super) fn draw_command_history_window(&mut self, ctx: &egui::Context) {
        if !self.cmd_history.window_open || self.dock.is_visible(DockItem::CommandHistory) {
            return;
        }
        let mut open = self.cmd_history.window_open;
        let mut dock_to_main = false;
        let title = tr("RShell · 本地跨主机命令历史").to_string();
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("rshell-command-history-window"),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([960.0, 600.0])
                .with_min_inner_size([520.0, 380.0])
                .with_resizable(true),
            |ui, class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    open = false;
                }
                ui.ctx().request_repaint_after(Duration::from_millis(120));
                let mut render_content = |ui: &mut egui::Ui| {
                    let dock_clicked = self.draw_command_history_body_inner(ui, true);
                    if dock_clicked {
                        dock_to_main = true;
                    }
                };
                if class == egui::ViewportClass::EmbeddedWindow {
                    render_content(ui);
                } else {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::NONE
                                .fill(ui.visuals().panel_fill)
                                .inner_margin(10.0),
                        )
                        .show(ui, render_content);
                }
            },
        );
        if dock_to_main {
            self.cmd_history.window_open = false;
            self.dock.ensure_tool_visible(DockItem::CommandHistory);
        } else {
            self.cmd_history.window_open = open;
        }
    }

    fn insert_history_draft_to_active_tab(&mut self, command: &str) {
        if self.ai_command.is_some()
            || self
                .agent
                .as_ref()
                .is_some_and(super::agent_view::Run::blocks_input)
        {
            self.message = tr("当前有待确认的 AI 命令操作，请先处理后再回填草稿").into();
            return;
        }
        #[cfg(windows)]
        if self.mcp.blocks_input() {
            self.message = tr("当前有待处理的 MCP 命令请求，请先处理后再回填草稿").into();
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.message = tr("当前没有打开的终端标签页").into();
            return;
        };
        if !tab.connected || tab.profile.tunnel_only {
            self.message = tr("当前活动终端未连接，无法回填命令草稿").into();
            return;
        }
        let is_alt = tab
            .terminal
            .try_lock()
            .map(|t| t.is_alt_screen())
            .unwrap_or(tab.capture.last_known_alt_screen);
        if is_alt {
            self.message =
                tr("当前终端处于全屏程序（如 vim / tmux）中，已取消直接回填，请先退出或使用复制")
                    .into();
            return;
        }
        if command.contains(['\n', '\r']) {
            tab.pending_paste = Some(command.to_string());
            tab.focus = true;
            return;
        }
        // Send sanitized single-line draft WITHOUT trailing `\r` so user can review/edit before pressing Enter.
        let safe_draft: String = command
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        if !safe_draft.is_empty() {
            tab.mark_paste_input();
            tab.input(safe_draft.into_bytes());
            tab.focus = true;
        }
    }

    fn send_history_record_to_ai(&mut self, record: &CommandRecord) {
        let target_tab_id = self
            .tabs
            .get(self.active)
            .map(|t| t.id)
            .or_else(|| self.tabs.first().map(|t| t.id));
        let Some(tab_id) = target_tab_id else {
            self.message = tr("请先打开至少一个会话标签").into();
            return;
        };
        let cwd_part = record
            .cwd_hint
            .as_deref()
            .map(|c| format!(" ({c})"))
            .unwrap_or_default();
        let exit_part = record
            .exit_code
            .map(|c| format!(" · exit={c}"))
            .unwrap_or_default();
        let prompt = if record.output_excerpt.trim().is_empty() {
            if is_en() {
                format!(
                    "Please explain or troubleshoot this command executed on host `{}`{}{}:\n```sh\n{}\n```",
                    record.host_label, cwd_part, exit_part, record.command
                )
            } else {
                format!(
                    "请帮我检查并排查在主机 `{}`{} 上执行的这条命令{}：\n```sh\n{}\n```",
                    record.host_label, cwd_part, exit_part, record.command
                )
            }
        } else if is_en() {
            format!(
                "Please troubleshoot this command and its output from host `{}`{}{}:\nCommand:\n```sh\n{}\n```\nOutput excerpt:\n```text\n{}\n```",
                record.host_label, cwd_part, exit_part, record.command, record.output_excerpt
            )
        } else {
            format!(
                "请帮我排查在主机 `{}`{} 上执行命令后的报错/输出{}：\n执行命令：\n```sh\n{}\n```\n输出摘要：\n```text\n{}\n```",
                record.host_label, cwd_part, exit_part, record.command, record.output_excerpt
            )
        };
        self.add_terminal_selection_to_ai(tab_id, &prompt);
    }

    pub(super) fn draw_command_history_body(&mut self, ui: &mut egui::Ui) {
        let _ = self.draw_command_history_body_inner(ui, false);
    }

    fn draw_command_history_body_inner(&mut self, ui: &mut egui::Ui, in_window: bool) -> bool {
        let mut request_dock = false;
        let en = is_en();
        let now_ms = now_timestamp_ms();
        let active_host_info = self
            .tabs
            .get(self.active)
            .map(|t| t.history_host_identity());

        // Collect distinct `(host_key, host_label)` across history for cross-host filter.
        let mut distinct_hosts: BTreeMap<String, String> = BTreeMap::new();
        for rec in &self.cmd_history.records {
            distinct_hosts
                .entry(rec.host_key.clone())
                .or_insert_with(|| rec.host_label.clone());
        }

        let query_lower = self.cmd_history.query.trim().to_lowercase();
        let active_host_key = active_host_info.as_ref().map(|(k, _, _)| k.as_str());

        let filtered_indices: Vec<usize> = self
            .cmd_history
            .records
            .iter()
            .enumerate()
            .filter(|(_, rec)| {
                if self.cmd_history.errors_only && !rec.has_error_hint {
                    return false;
                }
                if !self.cmd_history.source_filter.matches(rec.source) {
                    return false;
                }
                match &self.cmd_history.host_filter {
                    HostFilter::All => {}
                    HostFilter::CurrentTab => {
                        if Some(rec.host_key.as_str()) != active_host_key {
                            return false;
                        }
                    }
                    HostFilter::Specific(key) => {
                        if &rec.host_key != key {
                            return false;
                        }
                    }
                }
                if !query_lower.is_empty() {
                    let cwd = rec.cwd_hint.as_deref().unwrap_or("");
                    let matches = rec.command.to_lowercase().contains(&query_lower)
                        || rec.output_excerpt.to_lowercase().contains(&query_lower)
                        || rec.host_label.to_lowercase().contains(&query_lower)
                        || rec.host_key.to_lowercase().contains(&query_lower)
                        || cwd.to_lowercase().contains(&query_lower);
                    if !matches {
                        return false;
                    }
                }
                true
            })
            .map(|(idx, _)| idx)
            .collect();

        if let Some(sel) = self.cmd_history.selected_id
            && !filtered_indices
                .iter()
                .any(|&i| self.cmd_history.records[i].id == sel)
        {
            self.cmd_history.selected_id = None;
        }

        // Top toolbar row
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(composer_icons::image(
                Icon::History,
                ui.visuals().strong_text_color(),
            ));
            ui.strong(tr("跨主机历史与排查"));
            let count_text = if en {
                format!("{}/{}", filtered_indices.len(), self.cmd_history.records.len())
            } else {
                format!("{}/{} 条", filtered_indices.len(), self.cmd_history.records.len())
            };
            ui.weak(count_text);

            let help_resp = ui.add(
                composer_icons::image(Icon::Help, ui.visuals().weak_text_color())
                    .sense(egui::Sense::hover()),
            );
            help_resp.on_hover_text(tr(
                "仅在本地有界保存终端、CLI、MCP 与 AI 执行过的命令及脱敏输出快照（不依赖远端 history）。默认自动静默 vim / less / htop 等备用屏幕内部编辑，并自动丢弃无回显口令输入。",
            ));

            if !self.config.command_history.enabled {
                ui.colored_label(Color32::from_rgb(220, 140, 40), tr("记录已暂停"));
            }

            ui.separator();
            let err_btn = egui::Button::selectable(
                self.cmd_history.errors_only,
                RichText::new(tr("仅看报错")).size(12.0).color(
                    if self.cmd_history.errors_only {
                        Color32::from_rgb(235, 85, 85)
                    } else {
                        ui.visuals().text_color()
                    },
                ),
            );
            if ui
                .add(err_btn)
                .on_hover_text(tr("仅筛选非零退出码或输出命中报错特征的历史命令"))
                .clicked()
            {
                self.cmd_history.errors_only = !self.cmd_history.errors_only;
            }

            if ui
                .add(egui::Button::selectable(
                    self.cmd_history.timeline_mode,
                    RichText::new(tr("事故时间轴")).size(12.0),
                ))
                .on_hover_text(tr("按统一本机时钟混排多台主机的操作与报错输出，复盘跨主机故障因果链"))
                .clicked()
            {
                self.cmd_history.timeline_mode = !self.cmd_history.timeline_mode;
            }

            if ui
                .small_button(tr("设置"))
                .on_hover_text(tr("打开命令历史过滤规则与存储管理"))
                .clicked()
            {
                self.settings = true;
                self.settings_page = super::settings_view::SettingsPage::History;
            }
            if in_window
                && ui
                    .small_button(tr("停靠"))
                    .on_hover_text(tr("停靠到主窗口工作区"))
                    .clicked()
            {
                request_dock = true;
            }
        });

        // Search & Cross-host / Source filters row
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let search_id = egui::Id::unique("cmd_history_search");
            let avail = ui.available_width();
            let search_w = (avail - 230.0).clamp(130.0, 340.0);
            ui.add(composer_icons::image(
                Icon::Search,
                ui.visuals().weak_text_color(),
            ));
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut self.cmd_history.query)
                    .id(search_id)
                    .desired_width(search_w)
                    .hint_text(tr("搜命令、报错词、目录或主机…")),
            );
            if std::mem::take(&mut self.cmd_history.focus_search) {
                search_resp.request_focus();
            }
            if !self.cmd_history.query.is_empty()
                && ui
                    .add(
                        egui::Button::image(composer_icons::image(
                            Icon::X,
                            ui.visuals().weak_text_color(),
                        ))
                        .frame(false),
                    )
                    .on_hover_text(tr("清除搜索"))
                    .clicked()
            {
                self.cmd_history.query.clear();
            }

            let host_selected_text = match &self.cmd_history.host_filter {
                HostFilter::All => tr("全部主机").to_string(),
                HostFilter::CurrentTab => tr("当前主机").to_string(),
                HostFilter::Specific(k) => {
                    distinct_hosts.get(k).cloned().unwrap_or_else(|| k.clone())
                }
            };
            egui::ComboBox::from_id_salt("cmd_history_host_filter")
                .width(118.0)
                .selected_text(host_selected_text)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.cmd_history.host_filter,
                        HostFilter::All,
                        format!("{} ({})", tr("全部主机"), distinct_hosts.len()),
                    );
                    ui.selectable_value(
                        &mut self.cmd_history.host_filter,
                        HostFilter::CurrentTab,
                        tr("仅当前会话主机"),
                    );
                    if !distinct_hosts.is_empty() {
                        ui.separator();
                        for (key, label) in &distinct_hosts {
                            ui.selectable_value(
                                &mut self.cmd_history.host_filter,
                                HostFilter::Specific(key.clone()),
                                format!("{label} ({key})"),
                            );
                        }
                    }
                });

            egui::ComboBox::from_id_salt("cmd_history_source_filter")
                .width(92.0)
                .selected_text(self.cmd_history.source_filter.label())
                .show_ui(ui, |ui| {
                    for opt in [
                        SourceFilter::All,
                        SourceFilter::ManualOrPaste,
                        SourceFilter::Cli,
                        SourceFilter::Mcp,
                        SourceFilter::Ai,
                    ] {
                        ui.selectable_value(&mut self.cmd_history.source_filter, opt, opt.label());
                    }
                });
        });

        if !self.cmd_history.error.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, &self.cmd_history.error);
        }

        ui.separator();

        if filtered_indices.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(24.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(if self.cmd_history.records.is_empty() {
                            tr("暂无本地历史命令记录。在终端、rshell-cli 或 MCP 执行命令后将自动记录在此。")
                        } else {
                            tr("没有符合当前筛选条件的历史命令")
                        })
                        .weak(),
                    )
                    .wrap(),
                );
            });
            return request_dock;
        }

        let mut pending_draft_cmd: Option<String> = None;
        let mut pending_ai_rec: Option<CommandRecord> = None;
        let mut pending_copy_text: Option<String> = None;
        let mut close_detail = false;

        let body_h = ui.available_height().max(120.0);
        let body_w = ui.available_width();
        let has_detail = self.cmd_history.selected_id.is_some();

        if self.cmd_history.timeline_mode {
            egui::ScrollArea::vertical()
                .id_salt("cmd_history_timeline_scroll")
                .max_height(body_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for &idx in &filtered_indices {
                            let rec = &self.cmd_history.records[idx];
                            let border_col = if rec.has_error_hint {
                                Color32::from_rgb(210, 75, 75)
                            } else {
                                ui.visuals().widgets.noninteractive.bg_stroke.color
                            };
                            egui::Frame::new()
                                .fill(ui.visuals().faint_bg_color)
                                .stroke(egui::Stroke::new(1.0, border_col))
                                .corner_radius(6.0)
                                .inner_margin(8.0)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.monospace(
                                            RichText::new(display_timestamp_ms(rec.timestamp_ms))
                                                .size(11.5)
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                        draw_pill(
                                            ui,
                                            &rec.host_label,
                                            ui.visuals().widgets.inactive.bg_fill,
                                            ui.visuals().strong_text_color(),
                                        );
                                        draw_source_pill(ui, rec.source, en);
                                        if let Some(ms) = rec.duration_ms {
                                            ui.weak(display_duration_ms(ms));
                                        }
                                        draw_status_pill(ui, rec);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button(tr("AI 排查")).clicked() {
                                                    pending_ai_rec = Some(rec.clone());
                                                }
                                                if ui.small_button(tr("复制")).clicked() {
                                                    pending_copy_text = Some(rec.command.clone());
                                                }
                                                if ui
                                                    .small_button(tr("回填草稿"))
                                                    .on_hover_text(tr(
                                                        "填入当前活动终端提示符，不自动执行",
                                                    ))
                                                    .clicked()
                                                {
                                                    pending_draft_cmd = Some(rec.command.clone());
                                                }
                                            },
                                        );
                                    });
                                    ui.monospace(RichText::new(&rec.command).size(12.5).strong());
                                    if !rec.output_excerpt.is_empty() {
                                        egui::Frame::new()
                                            .fill(ui.visuals().extreme_bg_color)
                                            .corner_radius(4.0)
                                            .inner_margin(6.0)
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                let color = if rec.has_error_hint {
                                                    Color32::from_rgb(230, 95, 95)
                                                } else {
                                                    ui.visuals().weak_text_color()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&rec.output_excerpt)
                                                            .monospace()
                                                            .size(11.5)
                                                            .color(color),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                    }
                                });
                        }
                    });
                });
        } else if !has_detail {
            // Default clean full-width table list view: click any row to inspect details.
            self.draw_history_master_list(
                ui,
                &filtered_indices,
                body_w,
                body_h,
                now_ms,
                en,
                &mut pending_draft_cmd,
                &mut pending_copy_text,
            );
        } else if body_w >= 640.0 {
            // Side-by-side list + detail drawer (explicit top_down layout in each column!).
            let left_w = (body_w * 0.56).floor();
            let right_w = (body_w - left_w - 14.0).max(220.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.draw_history_master_list(
                            ui,
                            &filtered_indices,
                            left_w,
                            body_h,
                            now_ms,
                            en,
                            &mut pending_draft_cmd,
                            &mut pending_copy_text,
                        );
                    },
                );
                ui.separator();
                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.draw_history_detail_pane(
                            ui,
                            body_h,
                            active_host_key,
                            active_host_info.as_ref().map(|(_, l, _)| l.as_str()),
                            en,
                            &mut pending_draft_cmd,
                            &mut pending_ai_rec,
                            &mut pending_copy_text,
                            &mut close_detail,
                        );
                    },
                );
            });
        } else {
            // Narrow view: stacked list + detail drawer.
            let list_h = (body_h * 0.50).max(100.0);
            let detail_h = (body_h - list_h - 10.0).max(100.0);
            self.draw_history_master_list(
                ui,
                &filtered_indices,
                body_w,
                list_h,
                now_ms,
                en,
                &mut pending_draft_cmd,
                &mut pending_copy_text,
            );
            ui.separator();
            self.draw_history_detail_pane(
                ui,
                detail_h,
                active_host_key,
                active_host_info.as_ref().map(|(_, l, _)| l.as_str()),
                en,
                &mut pending_draft_cmd,
                &mut pending_ai_rec,
                &mut pending_copy_text,
                &mut close_detail,
            );
        }

        if close_detail {
            self.cmd_history.selected_id = None;
        }
        if let Some(text) = pending_copy_text {
            ui.ctx().copy_text(text);
        }
        if let Some(cmd) = pending_draft_cmd {
            self.insert_history_draft_to_active_tab(&cmd);
        }
        if let Some(rec) = pending_ai_rec {
            self.send_history_record_to_ai(&rec);
        }
        request_dock
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_history_master_list(
        &mut self,
        ui: &mut egui::Ui,
        filtered_indices: &[usize],
        avail_w: f32,
        max_h: f32,
        now_ms: i64,
        en: bool,
        pending_draft_cmd: &mut Option<String>,
        pending_copy_text: &mut Option<String>,
    ) {
        let mut clicked_id: Option<Uuid> = None;
        let compact = avail_w < 540.0;

        // Clean table column header
        let time_w = 68.0_f32;
        let host_w = if compact { 88.0 } else { 132.0 };
        let src_w = 62.0_f32;
        let status_w = if compact { 76.0 } else { 120.0 };
        let actions_w = if compact { 0.0 } else { 96.0 };
        let cmd_w = (avail_w - time_w - host_w - src_w - status_w - actions_w - 48.0).max(110.0);

        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .corner_radius(4.0)
            .show(ui, |ui| {
                ui.set_width((avail_w - 16.0).max(120.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add_sized(
                        [time_w, 18.0],
                        egui::Label::new(RichText::new(tr("时间")).weak().size(11.5)),
                    );
                    ui.add_sized(
                        [host_w, 18.0],
                        egui::Label::new(RichText::new(tr("主机")).weak().size(11.5)),
                    );
                    ui.add_sized(
                        [src_w, 18.0],
                        egui::Label::new(RichText::new(tr("来源")).weak().size(11.5)),
                    );
                    ui.add_sized(
                        [cmd_w, 18.0],
                        egui::Label::new(RichText::new(tr("命令")).weak().size(11.5)),
                    );
                    ui.add_sized(
                        [status_w, 18.0],
                        egui::Label::new(RichText::new(tr("状态 / 耗时")).weak().size(11.5)),
                    );
                    if !compact {
                        ui.add_sized(
                            [actions_w, 18.0],
                            egui::Label::new(RichText::new(tr("操作")).weak().size(11.5)),
                        );
                    }
                });
            });

        let list_h = (max_h - 32.0).max(60.0);
        egui::ScrollArea::vertical()
            .id_salt("cmd_history_master_scroll")
            .max_height(list_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (row_i, &idx) in filtered_indices.iter().enumerate() {
                        let rec = &self.cmd_history.records[idx];
                        let selected = self.cmd_history.selected_id == Some(rec.id);
                        let fill = if selected {
                            ui.visuals().selection.bg_fill
                        } else if row_i % 2 == 1 {
                            ui.visuals().faint_bg_color.gamma_multiply(0.55)
                        } else {
                            Color32::TRANSPARENT
                        };
                        let stroke = if selected {
                            egui::Stroke::new(
                                1.0,
                                ui.visuals().selection.stroke.color.gamma_multiply(0.55),
                            )
                        } else if rec.has_error_hint {
                            egui::Stroke::new(
                                1.0,
                                Color32::from_rgb(205, 75, 75).gamma_multiply(0.45),
                            )
                        } else {
                            egui::Stroke::NONE
                        };

                        let mut row_action_clicked = false;
                        let frame_resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width((avail_w - 22.0).max(120.0));
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.add_sized(
                                            [time_w, 20.0],
                                            egui::Label::new(
                                                RichText::new(display_relative_age(
                                                    rec.timestamp_ms,
                                                    now_ms,
                                                    en,
                                                ))
                                                .size(11.5)
                                                .color(ui.visuals().weak_text_color()),
                                            )
                                            .truncate(),
                                        );
                                        ui.add_sized(
                                            [host_w, 20.0],
                                            egui::Label::new(
                                                RichText::new(&rec.host_label).size(12.0).strong(),
                                            )
                                            .truncate(),
                                        );
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(src_w, 20.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                draw_source_pill(ui, rec.source, en);
                                            },
                                        );
                                        let cmd_preview = single_line_preview(&rec.command, 140);
                                        ui.add_sized(
                                            [cmd_w, 20.0],
                                            egui::Label::new(
                                                RichText::new(cmd_preview).monospace().size(12.2),
                                            )
                                            .truncate(),
                                        );
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(status_w, 20.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 4.0;
                                                draw_status_pill(ui, rec);
                                                if let Some(ms) = rec.duration_ms {
                                                    ui.label(
                                                        RichText::new(display_duration_ms(ms))
                                                            .size(11.0)
                                                            .color(ui.visuals().weak_text_color()),
                                                    );
                                                }
                                            },
                                        );
                                        if !compact {
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(actions_w, 20.0),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    if ui
                                                        .small_button(tr("回填"))
                                                        .on_hover_text(tr(
                                                            "回填到当前终端提示符，不自动回车",
                                                        ))
                                                        .clicked()
                                                    {
                                                        *pending_draft_cmd =
                                                            Some(rec.command.clone());
                                                        row_action_clicked = true;
                                                    }
                                                    if ui.small_button(tr("复制")).clicked() {
                                                        *pending_copy_text =
                                                            Some(rec.command.clone());
                                                        row_action_clicked = true;
                                                    }
                                                },
                                            );
                                        }
                                    });
                                    if rec.has_error_hint && !rec.output_excerpt.is_empty() {
                                        let first_err = rec
                                            .output_excerpt
                                            .lines()
                                            .find(|l| !l.trim().is_empty())
                                            .unwrap_or("");
                                        ui.horizontal(|ui| {
                                            ui.add_space(time_w + host_w + src_w + 18.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(single_line_preview(
                                                        first_err, 120,
                                                    ))
                                                    .monospace()
                                                    .size(11.2)
                                                    .color(Color32::from_rgb(225, 90, 90)),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    }
                                });
                            });

                        if !row_action_clicked {
                            let interact = ui.interact(
                                frame_resp.response.rect,
                                egui::Id::unique(("cmd_hist_row", rec.id)),
                                egui::Sense::click(),
                            );
                            if interact.clicked() {
                                clicked_id = Some(rec.id);
                            }
                            if interact.double_clicked() {
                                clicked_id = Some(rec.id);
                                *pending_draft_cmd = Some(rec.command.clone());
                            }
                        }
                    }
                });
            });

        if let Some(id) = clicked_id {
            // Clicking the already-selected row toggles detail pane closed; clicking another opens its details.
            if self.cmd_history.selected_id == Some(id) && pending_draft_cmd.is_none() {
                self.cmd_history.selected_id = None;
            } else {
                self.cmd_history.selected_id = Some(id);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_history_detail_pane(
        &self,
        ui: &mut egui::Ui,
        max_h: f32,
        active_host_key: Option<&str>,
        active_host_label: Option<&str>,
        en: bool,
        pending_draft_cmd: &mut Option<String>,
        pending_ai_rec: &mut Option<CommandRecord>,
        pending_copy_text: &mut Option<String>,
        close_detail: &mut bool,
    ) {
        let Some(rec) = self
            .cmd_history
            .selected_id
            .and_then(|id| self.cmd_history.records.iter().find(|r| r.id == id))
        else {
            return;
        };

        egui::ScrollArea::vertical()
            .id_salt("cmd_history_detail_scroll")
            .max_height(max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.horizontal(|ui| {
                        ui.strong(tr("命令详情"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button(tr("收起详情"))
                                .on_hover_text(tr("关闭详情抽屉，回到全宽列表"))
                                .clicked()
                            {
                                *close_detail = true;
                            }
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&rec.host_label);
                        ui.weak(format!("({})", rec.host_key));
                        draw_source_pill(ui, rec.source, en);
                        draw_status_pill(ui, rec);
                    });

                let mut meta = display_timestamp_ms(rec.timestamp_ms);
                if let Some(ref cwd) = rec.cwd_hint {
                    meta.push_str(&format!(" · {}: {cwd}", tr("目录")));
                }
                if let Some(ms) = rec.duration_ms {
                    meta.push_str(&format!(" · {}: {}", tr("耗时"), display_duration_ms(ms)));
                }
                ui.weak(meta);

                if let (Some(cur_key), Some(cur_label)) = (active_host_key, active_host_label)
                    && cur_key != rec.host_key
                {
                    egui::Frame::new()
                        .fill(ui.visuals().faint_bg_color)
                        .stroke(egui::Stroke::new(
                            1.0,
                            Color32::from_rgb(215, 155, 45).gamma_multiply(0.7),
                        ))
                        .corner_radius(5.0)
                        .inner_margin(6.0)
                        .show(ui, |ui| {
                            ui.colored_label(
                                Color32::from_rgb(220, 160, 50),
                                if en {
                                    format!(
                                        "Cross-host notice: recorded on `{}` vs active `{}`. Insert Draft will NOT press Enter.",
                                        rec.host_label, cur_label
                                    )
                                } else {
                                    format!(
                                        "跨主机提示：原记录执行于「{}」，当前活动终端为「{}」；回填草稿不会自动回车。",
                                        rec.host_label, cur_label
                                    )
                                },
                            );
                        });
                }

                // Action bar (kept near top so narrow/short panels never clip primary actions)
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(tr("回填草稿"))
                        .on_hover_text(tr("安全填入当前活动终端提示符，供修改确认后再回车（双击列表项亦可触发）"))
                        .clicked()
                    {
                        *pending_draft_cmd = Some(rec.command.clone());
                    }
                    if ui
                        .button(tr("AI 排查"))
                        .on_hover_text(tr("将原主机身份、执行命令与输出摘要发送到 AI 对话面板"))
                        .clicked()
                    {
                        *pending_ai_rec = Some(rec.clone());
                    }
                    if ui.button(tr("复制命令")).clicked() {
                        *pending_copy_text = Some(rec.command.clone());
                    }
                    if !rec.output_excerpt.is_empty() && ui.button(tr("复制输出")).clicked() {
                        *pending_copy_text = Some(rec.output_excerpt.clone());
                    }
                });

                ui.weak(tr("执行命令（已脱敏）："));
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .corner_radius(5.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&rec.command).monospace().size(12.2))
                                .selectable(true)
                                .wrap(),
                        );
                    });

                ui.weak(tr("关联输出快照 / 排查上下文（上限 4 KiB）："));
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .corner_radius(5.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if rec.output_excerpt.is_empty() {
                            ui.weak(if !self.config.command_history.capture_output {
                                tr("已在设置中关闭输出摘要保存")
                            } else {
                                tr("（无标准输出或正在等待输出静默结算）")
                            });
                        } else {
                            let out_color = if rec.has_error_hint {
                                Color32::from_rgb(230, 95, 95)
                            } else {
                                ui.visuals().text_color()
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&rec.output_excerpt)
                                        .monospace()
                                        .size(11.8)
                                        .color(out_color),
                                )
                                .selectable(true)
                                .wrap(),
                            );
                        }
                    });
                });
            });
    }

    pub(super) fn draw_command_history_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("本地命令历史与故障排查"));
        ui.weak(tr(
            "独立于远端服务器 history，在本地有界记录终端、rshell-cli、MCP 与 AI 执行过的命令及报错输出摘要。",
        ));
        ui.add_space(12.0);

        let mut next = self.config.command_history.clone();
        let mut toggle_changed = false;

        if ui
            .checkbox(&mut next.enabled, tr("启用本地跨主机命令历史记录"))
            .changed()
        {
            toggle_changed = true;
        }
        ui.add_enabled_ui(next.enabled, |ui| {
            if ui
                .checkbox(
                    &mut next.capture_output,
                    tr("保存命令输出摘要供问题排查（每条最多 4 KiB，自动脱敏）"),
                )
                .changed()
            {
                toggle_changed = true;
            }
            if ui
                .checkbox(
                    &mut next.ignore_alt_screen,
                    tr("备用屏幕自动静默（vim / nano / less / htop / tmux 内部编辑零记录）"),
                )
                .changed()
            {
                toggle_changed = true;
            }
            ui.weak(tr(
                "默认开启以防止 vim 编辑按键与 :wq 污染历史；若您经常在远端 tmux 内工作且希望记录内部按键，可临时关闭此项。",
            ));
        });

        if toggle_changed {
            self.submit(Action::CommandHistory(next.clone()), super::Pending::Update);
        }

        ui.add_space(12.0);
        ui.strong(tr("无回显口令与敏感凭据保护（强制开启）"));
        ui.weak(tr(
            "检测到无回显输入（如 sudo / ssh / passwd）时自动清零丢弃；命令行与输出中的密码参数、Token、URL 内嵌凭据与私钥块在落盘前自动遮盖。",
        ));

        ui.add_space(12.0);
        ui.strong(tr("自定义忽略命令正则（每行一条）"));
        ui.weak(tr(
            "匹配整条命令（已剥离提示符）时跳过记录；# 开头为注释行。",
        ));
        let draft_snapshot = {
            let draft = self
                .cmd_history
                .patterns_draft
                .get_or_insert_with(|| self.config.command_history.ignore_patterns.clone());
            ui.add(
                egui::TextEdit::multiline(draft)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            draft.clone()
        };
        if !self.cmd_history.patterns_error.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, &self.cmd_history.patterns_error);
        }
        let is_dirty = draft_snapshot != self.config.command_history.ignore_patterns;
        let mut save_clicked = false;
        let mut reset_clicked = false;
        ui.horizontal(|ui| {
            save_clicked = ui
                .add_enabled(is_dirty, egui::Button::new(tr("保存忽略规则")))
                .clicked();
            reset_clicked = ui.button(tr("恢复默认规则")).clicked();
        });
        if save_clicked {
            let mut candidate = self.config.command_history.clone();
            candidate.ignore_patterns = draft_snapshot;
            match candidate.validate() {
                Ok(()) => {
                    self.cmd_history.patterns_error.clear();
                    self.submit(Action::CommandHistory(candidate), super::Pending::Update);
                }
                Err(err) => {
                    self.cmd_history.patterns_error = err.to_string();
                }
            }
        } else if reset_clicked {
            let default_pat = rshell_core::cmd_history::default_ignore_patterns();
            self.cmd_history.patterns_draft = Some(default_pat.clone());
            self.cmd_history.patterns_error.clear();
            let mut candidate = self.config.command_history.clone();
            candidate.ignore_patterns = default_pat;
            self.submit(Action::CommandHistory(candidate), super::Pending::Update);
        }

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(6.0);
        ui.strong(tr("本地存储与清理"));
        ui.weak(format!(
            "{} command-history.db (SQLite WAL · {} {} {}, {} {} {})",
            tr("数据库文件："),
            tr("保留上限"),
            rshell_core::cmd_history::MAX_DB_RECORDS,
            tr("条"),
            tr("当前已加载"),
            self.cmd_history.records.len(),
            tr("条")
        ));
        ui.horizontal(|ui| {
            if ui.button(tr("打开跨主机历史窗口")).clicked() {
                self.settings = false;
                self.open_and_focus_command_history();
            }
            if ui
                .add_enabled(
                    !self.cmd_history.records.is_empty() || self.cmd_history.last_stamp.is_some(),
                    egui::Button::new(
                        RichText::new(tr("清空全部本地历史…"))
                            .color(Color32::from_rgb(225, 85, 85)),
                    ),
                )
                .clicked()
            {
                self.cmd_history.confirm_clear = true;
            }
        });

        if self.cmd_history.confirm_clear {
            let mut do_clear = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("confirm_clear_cmd_history")).show(ui.ctx(), |ui| {
                ui.set_width(360.0);
                ui.heading(tr("清空本地跨主机命令历史？"));
                ui.weak(tr(
                    "将删除本机保存的所有历史命令与输出排查快照（不影响远端服务器自身的 history 文件）。",
                ));
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tr("取消")).clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(
                            RichText::new(tr("确认清空")).color(Color32::from_rgb(230, 80, 80)),
                        )
                        .clicked()
                    {
                        do_clear = true;
                    }
                });
            });
            if cancel {
                self.cmd_history.confirm_clear = false;
            }
            if do_clear {
                self.cmd_history.confirm_clear = false;
                self.cmd_history.trigger_clear();
            }
        }
    }
}

fn single_line_preview(text: &str, max_chars: usize) -> String {
    let collapsed = text.replace(['\r', '\n'], " ↵ ");
    let mut out = String::new();
    for (i, ch) in collapsed.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn draw_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(fg));
        });
}

fn draw_source_pill(ui: &mut egui::Ui, source: CommandSource, en: bool) {
    let label = if en {
        source.label_en()
    } else {
        source.label_zh()
    };
    let fg = match source {
        CommandSource::Cli => Color32::from_rgb(75, 175, 240),
        CommandSource::Mcp => Color32::from_rgb(175, 125, 245),
        CommandSource::Ai => Color32::from_rgb(70, 195, 155),
        CommandSource::Paste | CommandSource::Manual => ui.visuals().weak_text_color(),
    };
    draw_pill(ui, label, ui.visuals().extreme_bg_color, fg);
}

fn draw_status_pill(ui: &mut egui::Ui, rec: &CommandRecord) {
    if rec.has_error_hint {
        let label = match rec.exit_code {
            Some(code) if code != 0 => format!("Exit {code}"),
            _ => tr("疑似报错").to_string(),
        };
        draw_pill(
            ui,
            &label,
            Color32::from_rgba_unmultiplied(220, 70, 70, 38),
            Color32::from_rgb(235, 95, 95),
        );
    } else if rec.is_tui {
        draw_pill(
            ui,
            tr("TUI 已静默"),
            Color32::from_rgba_unmultiplied(80, 150, 235, 34),
            Color32::from_rgb(100, 170, 245),
        );
    } else if let Some(0) = rec.exit_code {
        draw_pill(
            ui,
            "Exit 0",
            Color32::from_rgba_unmultiplied(65, 185, 110, 32),
            Color32::from_rgb(80, 195, 120),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rshell_core::{config::Config, ssh};

    fn test_app() -> (tempfile::TempDir, egui::Context, App) {
        let dir = tempfile::tempdir_in(std::env::temp_dir()).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            dir.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        app.tabs[0].connected = true;
        app.tabs[0].local = false;
        app.tabs[0].profile.name = "prod-web-01".into();
        app.tabs[0].profile.host = "10.0.1.12".into();
        app.tabs[0].profile.port = 22;
        app.tabs[0].profile.username = "root".into();
        // Drain initial empty terminal demo buffer and seed clean prompt.
        app.tabs[0].terminal.lock().unwrap().clear_screen();
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"root@prod-web-01:/etc/nginx# ");
        app.tick_command_history(&ctx);
        (dir, ctx, app)
    }

    #[test]
    fn captures_tab_completed_command_ignores_vim_alt_screen_and_drops_no_echo_password() {
        let (_dir, ctx, mut app) = test_app();

        // 1. User types `ng` + `<Tab>`, remote shell completes to `nginx -t`, user presses Enter.
        app.tabs[0].input(b"ng\t".to_vec());
        app.tabs[0].terminal.lock().unwrap().feed(b"nginx -t");
        app.tabs[0].input(b"\r".to_vec());
        app.tick_command_history(&ctx);

        assert_eq!(app.cmd_history.records.len(), 1);
        assert_eq!(app.cmd_history.records[0].command, "nginx -t");
        assert_eq!(
            app.cmd_history.records[0].cwd_hint.as_deref(),
            Some("/etc/nginx")
        );
        assert_eq!(app.cmd_history.records[0].source, CommandSource::Manual);

        // Remote prints error output and next prompt; advancing another command settles previous output.
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"\r\nnginx: [emerg] unknown directive\r\nroot@prod-web-01:/etc/nginx# ");

        // 2. User launches `vim api.conf`, terminal enters ALT_SCREEN (?1049h), types edits and `:wq\r`.
        app.tabs[0].input(b"vim api.conf".to_vec());
        app.tabs[0].terminal.lock().unwrap().feed(b"vim api.conf");
        app.tabs[0].input(b"\r".to_vec());
        app.tick_command_history(&ctx);

        // Previous `nginx -t` output should now be settled with error hint!
        let nginx_rec = app
            .cmd_history
            .records
            .iter()
            .find(|r| r.command == "nginx -t")
            .unwrap();
        assert!(nginx_rec.has_error_hint);
        assert!(nginx_rec.output_excerpt.contains("[emerg]"));

        // Enter vim alternate screen and type inside vim.
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"\x1b[?1049h~ vim screen");
        app.tick_command_history(&ctx);
        app.tabs[0].input(b"iserver_name test;\r\x1b:wq\r".to_vec());
        app.tick_command_history(&ctx);

        // Only `vim api.conf` and `nginx -t` exist; `:wq` and edits were NOT recorded!
        assert_eq!(app.cmd_history.records.len(), 2);
        assert_eq!(app.cmd_history.records[0].command, "vim api.conf");

        // Exit vim (?1049l) -> `vim api.conf` settles as `is_tui = true`.
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"\x1b[?1049l\r\nroot@prod-web-01:/etc/nginx# ");
        app.tick_command_history(&ctx);
        assert!(app.cmd_history.records[0].is_tui);

        // 3. No-echo `sudo` password prompt: user types secret keys, screen does NOT echo, presses Enter.
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"[sudo] password for ops: ");
        app.tick_command_history(&ctx);
        app.tabs[0].input(b"SuperSecretPassword123!".to_vec());
        app.tabs[0].input(b"\r".to_vec());
        app.tick_command_history(&ctx);

        assert_eq!(app.cmd_history.records.len(), 2);
        assert!(
            !app.cmd_history
                .records
                .iter()
                .any(|r| r.command.contains("SuperSecret"))
        );

        // 4. Pasting multiline password into a password prompt (non-bracketed) is ALSO blocked!
        app.tabs[0].mark_paste_input();
        app.tabs[0].input(b"PastedSecretPass!\r".to_vec());
        app.tick_command_history(&ctx);
        assert_eq!(app.cmd_history.records.len(), 2);
        assert!(
            !app.cmd_history
                .records
                .iter()
                .any(|r| r.command.contains("PastedSecret"))
        );

        // 5. ArrowUp shell history recall + repaint frame + Enter preserves recalled command!
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"\r\nroot@prod-web-01:/etc/nginx# ");
        app.tick_command_history(&ctx);
        app.tabs[0].input(b"\x1b[A".to_vec()); // ArrowUp
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"systemctl reload nginx");
        // Repaint frame happens BEFORE user presses Enter: baseline must NOT be overwritten!
        app.tick_command_history(&ctx);
        app.tabs[0].input(b"\r".to_vec());
        app.tick_command_history(&ctx);
        assert_eq!(app.cmd_history.records.len(), 3);
        assert_eq!(app.cmd_history.records[0].command, "systemctl reload nginx");

        // 6. Bracketed Paste (`\x1b[200~...\x1b[201~`) + repaint frame + Enter records Paste command!
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"\r\nroot@prod-web-01:/etc/nginx# ");
        app.tick_command_history(&ctx);
        app.tabs[0].mark_paste_input();
        app.tabs[0].input(b"\x1b[200~journalctl -u nginx -n 20\x1b[201~".to_vec());
        app.tabs[0]
            .terminal
            .lock()
            .unwrap()
            .feed(b"journalctl -u nginx -n 20");
        app.tick_command_history(&ctx);
        app.tabs[0].input(b"\r".to_vec());
        app.tick_command_history(&ctx);
        assert_eq!(app.cmd_history.records.len(), 4);
        assert_eq!(
            app.cmd_history.records[0].command,
            "journalctl -u nginx -n 20"
        );
        assert_eq!(app.cmd_history.records[0].source, CommandSource::Paste);
    }

    #[test]
    fn mcp_and_ai_commands_are_recorded_once_and_insert_draft_never_sends_carriage_return() {
        let (_dir, ctx, mut app) = test_app();

        app.tabs[0].submit_programmatic_command("df -h", CommandSource::Mcp);
        app.tick_command_history(&ctx);
        assert_eq!(app.cmd_history.records.len(), 1);
        assert_eq!(app.cmd_history.records[0].command, "df -h");
        assert_eq!(app.cmd_history.records[0].source, CommandSource::Mcp);

        app.tabs[0].test_sent.clear();
        app.insert_history_draft_to_active_tab("systemctl status nginx");
        assert!(matches!(
            app.tabs[0].test_sent.as_slice(),
            [ssh::Command::Input(bytes)] if bytes == b"systemctl status nginx"
        ));

        // Verify Ctrl+Shift+H / open_and_focus opens standalone window by default (non-docked),
        // shows list-only view with no detail pane selected initially, and renders cleanly when
        // a row is clicked to open details.
        app.open_and_focus_command_history();
        assert!(app.cmd_history.window_open);
        assert!(!app.dock.is_visible(DockItem::CommandHistory));
        assert!(app.cmd_history.selected_id.is_none());
        let first_id = app.cmd_history.records[0].id;
        for selected in [None, Some(first_id)] {
            app.cmd_history.selected_id = selected;
            for width in [960.0_f32, 320.0_f32] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 480.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        app.draw_command_history_body(ui);
                    },
                );
                out.textures_delta.clear();
            }
        }
    }

    #[test]
    fn floating_command_history_panel_does_not_grow_across_frames() {
        let (_dir, ctx, mut app) = test_app();
        let initial_rect =
            egui::Rect::from_min_size(egui::pos2(80.0, 80.0), egui::vec2(520.0, 380.0));
        app.dock.float_item(DockItem::CommandHistory, initial_rect);

        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 700.0));
        for _ in 0..20 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                |ui| {
                    let _ = app.draw_dock_workspace(ui, &ctx, true, false);
                },
            );
            out.textures_delta.clear();
        }

        let fp = app
            .dock
            .floating
            .iter()
            .find(|p| p.item == DockItem::CommandHistory)
            .expect("floating command history panel should exist");
        assert!(
            (fp.rect.width() - 520.0).abs() <= 1.0,
            "width drifted to {}",
            fp.rect.width()
        );
        assert!(
            (fp.rect.height() - 380.0).abs() <= 1.0,
            "height drifted to {}",
            fp.rect.height()
        );
        assert!(fp.rect.right() <= viewport.right());
    }
}
