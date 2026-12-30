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
        display_timestamp_ms, extract_command_from_line, format_terminal_output_excerpt,
        host_identity, is_secret_prompt, now_timestamp_ms, redact_command, should_ignore_command,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryPanelAction {
    None,
    DockToMain,
    PopOutWindow,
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
    pub window_initial_pos: Option<egui::Pos2>,
    pub detail_split_ratio: f32,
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
            window_initial_pos: None,
            detail_split_ratio: 0.58,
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

    pub(super) fn pop_out_command_history_window(
        &mut self,
        ctx: &egui::Context,
        drop_pointer: Option<egui::Pos2>,
    ) {
        self.dock.remove_item(DockItem::CommandHistory);
        if let Some(pointer) = drop_pointer
            && let Some(outer) = ctx.input(|i| i.viewport().outer_rect)
        {
            let pos = egui::pos2(
                (outer.min.x + pointer.x - 180.0).max(0.0),
                (outer.min.y + pointer.y - 24.0).max(0.0),
            );
            self.cmd_history.window_initial_pos = Some(pos);
        }
        self.cmd_history.window_open = true;
    }

    pub(super) fn draw_command_history_window(&mut self, ctx: &egui::Context) {
        if !self.cmd_history.window_open || self.dock.is_visible(DockItem::CommandHistory) {
            return;
        }
        let mut open = self.cmd_history.window_open;
        let mut dock_to_main = false;
        let title = tr("RShell · 本地跨主机命令历史").to_string();
        let mut builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_icon(crate::brand::window_icon())
            .with_inner_size([1020.0, 650.0])
            .with_min_inner_size([500.0, 360.0])
            .with_resizable(true);
        if let Some(pos) = self.cmd_history.window_initial_pos.take() {
            builder = builder.with_position(pos);
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("rshell-command-history-window"),
            builder,
            |ui, class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    open = false;
                }
                if class != egui::ViewportClass::EmbeddedWindow {
                    crate::app::apply_immediate_viewport_clipboard_shortcuts(ui);
                }
                ui.ctx().request_repaint_after(Duration::from_millis(120));
                let dark = !self.config.light_theme;
                let surface = crate::ui_appearance::modern_surface(&self.config, dark);
                let mut render_content = |ui: &mut egui::Ui| {
                    if self.draw_command_history_body_inner(ui, true)
                        == HistoryPanelAction::DockToMain
                    {
                        dock_to_main = true;
                    }
                };
                if class == egui::ViewportClass::EmbeddedWindow {
                    render_content(ui);
                } else {
                    let outer_pad = (surface.density.dock_gap + 4.0).round() as i8;
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::NONE
                                .fill(surface.canvas_bg)
                                .inner_margin(egui::Margin::same(outer_pad)),
                        )
                        .show(ui, |ui| {
                            egui::Frame::NONE
                                .fill(surface.card_bg)
                                .stroke(surface.border)
                                .corner_radius(surface.corners.card)
                                .inner_margin(egui::Margin::same(surface.density.card_padding))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.set_min_height(ui.available_height());
                                    render_content(ui);
                                });
                        });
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
            self.message = tr("当前有待确认的 AI 命令操作，请先处理后再复制到终端").into();
            return;
        }
        #[cfg(windows)]
        if self.mcp.blocks_input() {
            self.message = tr("当前有待处理的 MCP 命令请求，请先处理后再复制到终端").into();
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.message = tr("当前没有打开的终端标签页").into();
            return;
        };
        if !tab.connected || tab.profile.tunnel_only {
            self.message = tr("当前活动终端未连接，无法复制命令到终端").into();
            return;
        }
        let is_alt = tab
            .terminal
            .try_lock()
            .map(|t| t.is_alt_screen())
            .unwrap_or(tab.capture.last_known_alt_screen);
        if is_alt {
            self.message =
                tr("当前终端处于全屏程序（如 vim / tmux）中，已取消复制到终端，请先退出或使用复制")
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

    pub(super) fn draw_command_history_body(&mut self, ui: &mut egui::Ui) -> HistoryPanelAction {
        self.draw_command_history_body_inner(ui, false)
    }

    fn draw_command_history_body_inner(
        &mut self,
        ui: &mut egui::Ui,
        in_window: bool,
    ) -> HistoryPanelAction {
        let mut panel_action = HistoryPanelAction::None;
        let en = is_en();
        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);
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

        let base_font = self.config.ui_font_size;
        let small_font = (base_font - 1.5).max(10.0);
        let control_r = surface.corners.control;
        let badge_r = surface.corners.badge;
        let density_scale = surface.density.scale;
        let subtle_border = surface.border;
        let err_red = if dark {
            Color32::from_rgb(248, 113, 113)
        } else {
            Color32::from_rgb(185, 28, 28)
        };
        let err_pill_bg = if dark {
            Color32::from_rgba_unmultiplied(220, 72, 72, 42)
        } else {
            Color32::from_rgba_unmultiplied(220, 38, 38, 22)
        };
        let text_col = ui.visuals().text_color();
        let btn_h = (25.0 * density_scale).clamp(22.0, 32.0);
        let toolbar_btn = |label: &str, active: bool, active_fg: Color32, active_bg: Color32| {
            let fg = if active { active_fg } else { text_col };
            let bg = if active { active_bg } else { surface.pill_bg };
            let stroke = if active {
                egui::Stroke::new(1.2, active_fg)
            } else {
                subtle_border
            };
            egui::Button::new(
                RichText::new(label)
                    .size((base_font - 1.0).max(11.0))
                    .color(fg),
            )
            .fill(bg)
            .stroke(stroke)
            .corner_radius(control_r)
            .min_size(egui::vec2(0.0, btn_h))
        };

        // Top toolbar row: unified height & consistent pill styling
        ui.spacing_mut().item_spacing.y = (8.0 * density_scale).round();
        let header_avail = ui.available_width();
        let draw_title_left = |ui: &mut egui::Ui| {
            ui.add(composer_icons::image_sized(
                Icon::History,
                15.0,
                surface.accent,
            ));
            let title_text = if in_window {
                tr("跨主机历史与排查")
            } else {
                tr("跨主机排查")
            };
            ui.label(RichText::new(title_text).size(base_font + 1.0).strong());
            let count_text = if en {
                format!(
                    "{}/{}",
                    filtered_indices.len(),
                    self.cmd_history.records.len()
                )
            } else {
                format!(
                    "{}/{} 条",
                    filtered_indices.len(),
                    self.cmd_history.records.len()
                )
            };
            draw_pill(
                ui,
                &count_text,
                surface.pill_bg,
                ui.visuals().weak_text_color(),
                small_font,
                badge_r,
            );
            let help_resp = ui.add(
                composer_icons::image(Icon::Help, ui.visuals().weak_text_color())
                    .fit_to_exact_size(egui::vec2(14.0, 14.0))
                    .sense(egui::Sense::hover()),
            );
            help_resp.on_hover_text(tr(
                "仅在本地有界保存终端、CLI、MCP 与 AI 执行过的命令及脱敏输出快照（不依赖远端 history）。默认自动静默 vim / less / htop 等备用屏幕内部编辑，并自动丢弃无回显口令输入。",
            ));
            if !self.config.command_history.enabled {
                draw_pill(
                    ui,
                    tr("记录已暂停"),
                    Color32::from_rgba_unmultiplied(217, 119, 6, if dark { 38 } else { 22 }),
                    if dark {
                        Color32::from_rgb(251, 191, 36)
                    } else {
                        Color32::from_rgb(180, 83, 9)
                    },
                    small_font,
                    badge_r,
                );
            }
        };

        if header_avail >= 520.0 {
            ui.horizontal(|ui| {
                ui.set_height(26.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                draw_title_left(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if in_window {
                        if ui
                            .add(toolbar_btn(
                                tr("停靠"),
                                false,
                                surface.accent,
                                surface.pill_active_bg,
                            ))
                            .on_hover_text(tr("停靠到主窗口工作区"))
                            .clicked()
                        {
                            panel_action = HistoryPanelAction::DockToMain;
                        }
                    } else if ui
                        .add(toolbar_btn(
                            tr("独立窗口"),
                            false,
                            surface.accent,
                            surface.pill_active_bg,
                        ))
                        .on_hover_text(tr("弹出为独立窗口，可自由拖出主窗口并调节大小"))
                        .clicked()
                    {
                        panel_action = HistoryPanelAction::PopOutWindow;
                    }
                    if ui
                        .add(toolbar_btn(
                            tr("设置"),
                            false,
                            surface.accent,
                            surface.pill_active_bg,
                        ))
                        .on_hover_text(tr("打开命令历史过滤规则与存储管理"))
                        .clicked()
                    {
                        self.settings = true;
                        self.settings_page = super::settings_view::SettingsPage::History;
                    }
                    if ui
                        .add(toolbar_btn(
                            tr("事故时间轴"),
                            self.cmd_history.timeline_mode,
                            surface.accent,
                            surface.pill_active_bg,
                        ))
                        .on_hover_text(tr(
                            "按统一本机时钟混排多台主机的操作与报错输出，复盘跨主机故障因果链",
                        ))
                        .clicked()
                    {
                        self.cmd_history.timeline_mode = !self.cmd_history.timeline_mode;
                    }
                    if ui
                        .add(toolbar_btn(
                            tr("仅看报错"),
                            self.cmd_history.errors_only,
                            err_red,
                            err_pill_bg,
                        ))
                        .on_hover_text(tr("仅筛选非零退出码或输出命中报错特征的历史命令"))
                        .clicked()
                    {
                        self.cmd_history.errors_only = !self.cmd_history.errors_only;
                    }
                });
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
                draw_title_left(ui);
                if ui
                    .add(toolbar_btn(
                        tr("仅看报错"),
                        self.cmd_history.errors_only,
                        err_red,
                        err_pill_bg,
                    ))
                    .on_hover_text(tr("仅筛选非零退出码或输出命中报错特征的历史命令"))
                    .clicked()
                {
                    self.cmd_history.errors_only = !self.cmd_history.errors_only;
                }
                if ui
                    .add(toolbar_btn(
                        tr("事故时间轴"),
                        self.cmd_history.timeline_mode,
                        surface.accent,
                        surface.pill_active_bg,
                    ))
                    .on_hover_text(tr(
                        "按统一本机时钟混排多台主机的操作与报错输出，复盘跨主机故障因果链",
                    ))
                    .clicked()
                {
                    self.cmd_history.timeline_mode = !self.cmd_history.timeline_mode;
                }
                if ui
                    .add(toolbar_btn(
                        tr("设置"),
                        false,
                        surface.accent,
                        surface.pill_active_bg,
                    ))
                    .on_hover_text(tr("打开命令历史过滤规则与存储管理"))
                    .clicked()
                {
                    self.settings = true;
                    self.settings_page = super::settings_view::SettingsPage::History;
                }
                if in_window {
                    if ui
                        .add(toolbar_btn(
                            tr("停靠"),
                            false,
                            surface.accent,
                            surface.pill_active_bg,
                        ))
                        .on_hover_text(tr("停靠到主窗口工作区"))
                        .clicked()
                    {
                        panel_action = HistoryPanelAction::DockToMain;
                    }
                } else if ui
                    .add(toolbar_btn(
                        tr("独立窗口"),
                        false,
                        surface.accent,
                        surface.pill_active_bg,
                    ))
                    .on_hover_text(tr("弹出为独立窗口，可自由拖出主窗口并调节大小"))
                    .clicked()
                {
                    panel_action = HistoryPanelAction::PopOutWindow;
                }
            });
        }

        // Search & Cross-host / Source filters row (unified 26px height, full-width search bar)
        let filter_avail = ui.available_width();
        let host_combo_w = 128.0_f32;
        let src_combo_w = 96.0_f32;
        let single_row_filters = filter_avail >= 430.0;
        let search_box_w = if single_row_filters {
            (filter_avail - host_combo_w - src_combo_w - 28.0).max(140.0)
        } else {
            filter_avail.max(140.0)
        };
        let search_id = egui::Id::unique("cmd_history_search");
        let search_focused = ui.memory(|m| m.has_focus(search_id));

        let draw_search_box =
            |ui: &mut egui::Ui, query: &mut String, focus_search: &mut bool, box_w: f32| {
                let stroke = if search_focused {
                    egui::Stroke::new(1.5, surface.accent)
                } else {
                    subtle_border
                };
                egui::Frame::NONE
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(stroke)
                    .corner_radius(control_r)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width((box_w - 16.0).max(90.0));
                        ui.set_height((20.0 * density_scale).clamp(18.0, 26.0));
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add(
                                composer_icons::image(
                                    Icon::Search,
                                    if search_focused {
                                        surface.accent
                                    } else {
                                        ui.visuals().weak_text_color()
                                    },
                                )
                                .fit_to_exact_size(egui::vec2(13.5, 13.5)),
                            );
                            let clear_reserve = if query.is_empty() { 0.0 } else { 20.0 };
                            let edit_w = (ui.available_width() - clear_reserve).max(60.0);
                            let search_resp = ui.add(
                                egui::TextEdit::singleline(query)
                                    .id(search_id)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(edit_w)
                                    .hint_text(tr("搜命令、报错词、目录或主机…")),
                            );
                            if std::mem::take(focus_search) {
                                search_resp.request_focus();
                            }
                            search_resp.context_menu(|ui| {
                                if ui.button(tr("粘贴")).clicked() {
                                    if let Some(clip) = crate::app::read_system_clipboard_text() {
                                        let single_line = clip.replace(['\r', '\n'], " ");
                                        let mut state =
                                            egui::text_edit::TextEditState::load(ui.ctx(), search_id)
                                                .unwrap_or_default();
                                        let char_len = query.chars().count();
                                        let insert_idx = if let Some(range) =
                                            state.cursor.char_range()
                                        {
                                            let a = usize::from(range.primary.index);
                                            let b = usize::from(range.secondary.index);
                                            let start_char = a.min(b).min(char_len);
                                            let end_char = a.max(b).min(char_len);
                                            let start_byte = query
                                                .char_indices()
                                                .nth(start_char)
                                                .map(|(b, _)| b)
                                                .unwrap_or(query.len());
                                            let end_byte = query
                                                .char_indices()
                                                .nth(end_char)
                                                .map(|(b, _)| b)
                                                .unwrap_or(query.len());
                                            query.replace_range(start_byte..end_byte, &single_line);
                                            start_char + single_line.chars().count()
                                        } else {
                                            query.push_str(&single_line);
                                            query.chars().count()
                                        };
                                        state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::one(
                                                egui::text::CCursor::new(insert_idx),
                                            ),
                                        ));
                                        state.store(ui.ctx(), search_id);
                                        ui.memory_mut(|m| m.request_focus(search_id));
                                    }
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(!query.is_empty(), egui::Button::new(tr("复制")))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(query.clone());
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(!query.is_empty(), egui::Button::new(tr("清空")))
                                    .clicked()
                                {
                                    query.clear();
                                    ui.memory_mut(|m| m.request_focus(search_id));
                                    ui.close();
                                }
                            });
                            if !query.is_empty()
                                && ui
                                    .add(
                                        egui::Button::image(
                                            composer_icons::image(
                                                Icon::X,
                                                ui.visuals().weak_text_color(),
                                            )
                                            .fit_to_exact_size(egui::vec2(12.0, 12.0)),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(tr("清除搜索"))
                                    .clicked()
                            {
                                query.clear();
                            }
                        });
                    });
            };

        let host_selected_text = match &self.cmd_history.host_filter {
            HostFilter::All => tr("全部主机").to_string(),
            HostFilter::CurrentTab => tr("当前主机").to_string(),
            HostFilter::Specific(k) => distinct_hosts.get(k).cloned().unwrap_or_else(|| k.clone()),
        };

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            draw_search_box(
                ui,
                &mut self.cmd_history.query,
                &mut self.cmd_history.focus_search,
                search_box_w,
            );
            egui::ComboBox::from_id_salt("cmd_history_host_filter")
                .width(host_combo_w)
                .height(220.0)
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
                .width(src_combo_w)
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
            ui.colored_label(err_red, &self.cmd_history.error);
        }

        if filtered_indices.is_empty() {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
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
            return panel_action;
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
                        ui.spacing_mut().item_spacing.y = (6.0 * density_scale).round();
                        for &idx in &filtered_indices {
                            let rec = &self.cmd_history.records[idx];
                            let card_bg = if rec.has_error_hint {
                                Color32::from_rgba_unmultiplied(
                                    220,
                                    68,
                                    68,
                                    if dark { 20 } else { 12 },
                                )
                            } else {
                                surface.pill_bg
                            };
                            let v_pad = (8.0 * density_scale).round() as i8;
                            let frame_resp = egui::Frame::NONE
                                .fill(card_bg)
                                .stroke(subtle_border)
                                .corner_radius(surface.corners.card)
                                .inner_margin(egui::Margin {
                                    left: 12,
                                    right: 10,
                                    top: v_pad,
                                    bottom: v_pad,
                                })
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width() - 22.0).max(120.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.monospace(
                                            RichText::new(display_timestamp_ms(rec.timestamp_ms))
                                                .size(small_font)
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                        draw_pill(
                                            ui,
                                            &rec.host_label,
                                            surface.card_bg,
                                            ui.visuals().strong_text_color(),
                                            small_font,
                                            badge_r,
                                        );
                                        draw_source_pill(ui, rec.source, en, &surface, small_font);
                                        if let Some(ms) = rec.duration_ms {
                                            ui.label(
                                                RichText::new(display_duration_ms(ms))
                                                    .size(small_font)
                                                    .color(ui.visuals().weak_text_color()),
                                            );
                                        }
                                        draw_status_pill(ui, rec, dark, small_font, badge_r);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 4.0;
                                                if ui
                                                    .add(row_action_btn(
                                                        tr("AI 排查"),
                                                        &surface,
                                                        subtle_border,
                                                        ui.visuals().text_color(),
                                                        small_font,
                                                    ))
                                                    .clicked()
                                                {
                                                    pending_ai_rec = Some(rec.clone());
                                                }
                                                if ui
                                                    .add(row_action_btn(
                                                        tr("复制"),
                                                        &surface,
                                                        subtle_border,
                                                        ui.visuals().text_color(),
                                                        small_font,
                                                    ))
                                                    .clicked()
                                                {
                                                    pending_copy_text = Some(rec.command.clone());
                                                }
                                                if ui
                                                    .add(row_action_btn(
                                                        tr("复制到终端"),
                                                        &surface,
                                                        subtle_border,
                                                        ui.visuals().text_color(),
                                                        small_font,
                                                    ))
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
                                    ui.add_space(3.0);
                                    ui.monospace(
                                        RichText::new(&rec.command)
                                            .size((base_font - 0.5).max(11.5))
                                            .strong(),
                                    );
                                    if !rec.output_excerpt.is_empty() {
                                        ui.add_space(3.0);
                                        egui::Frame::NONE
                                            .fill(surface.card_bg)
                                            .stroke(subtle_border)
                                            .corner_radius(control_r)
                                            .inner_margin(8.0)
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                let color = if rec.has_error_hint {
                                                    err_red
                                                } else {
                                                    ui.visuals().weak_text_color()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&rec.output_excerpt)
                                                            .monospace()
                                                            .size(small_font)
                                                            .color(color),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                    }
                                });
                            if rec.has_error_hint {
                                let r = frame_resp.response.rect;
                                let bar = egui::Rect::from_min_max(
                                    egui::pos2(r.left() + 1.0, r.top() + 4.0),
                                    egui::pos2(r.left() + 4.0, r.bottom() - 4.0),
                                );
                                ui.painter().rect_filled(bar, 2.0, err_red);
                            }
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
                en,
                &surface,
                &mut pending_draft_cmd,
                &mut pending_copy_text,
            );
        } else if body_w >= 620.0 {
            // Side-by-side list + resizable detail drawer.
            let ratio = self.cmd_history.detail_split_ratio.clamp(0.38, 0.76);
            let split_gap = 10.0;
            let min_left = 320.0_f32;
            let min_right = 240.0_f32;
            let left_w = (body_w * ratio)
                .clamp(min_left, (body_w - min_right - split_gap).max(min_left))
                .floor();
            let right_w = (body_w - left_w - split_gap).max(min_right);
            let mut next_ratio = None;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.draw_history_master_list(
                            ui,
                            &filtered_indices,
                            left_w,
                            body_h,
                            en,
                            &surface,
                            &mut pending_draft_cmd,
                            &mut pending_copy_text,
                        );
                    },
                );
                let (sep_rect, sep_resp) =
                    ui.allocate_exact_size(egui::vec2(split_gap, body_h), egui::Sense::drag());
                let active_sep = sep_resp.hovered() || sep_resp.dragged();
                if active_sep {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let line_x = sep_rect.center().x;
                let line_stroke = if active_sep {
                    egui::Stroke::new(2.0, surface.accent)
                } else {
                    egui::Stroke::new(1.0, surface.border.color.gamma_multiply(0.38))
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(line_x, sep_rect.top() + 2.0),
                        egui::pos2(line_x, sep_rect.bottom() - 2.0),
                    ],
                    line_stroke,
                );
                if sep_resp.dragged() {
                    let delta = sep_resp.drag_delta().x;
                    if delta.abs() > 0.01 {
                        next_ratio = Some(((left_w + delta) / body_w.max(1.0)).clamp(0.38, 0.76));
                    }
                }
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
                            &surface,
                            &mut pending_draft_cmd,
                            &mut pending_ai_rec,
                            &mut pending_copy_text,
                            &mut close_detail,
                        );
                    },
                );
            });
            if let Some(r) = next_ratio {
                self.cmd_history.detail_split_ratio = r;
            }
        } else {
            // Narrow view: stacked list + detail drawer.
            let list_h = (body_h * 0.48).max(100.0);
            let detail_h = (body_h - list_h - 10.0).max(100.0);
            self.draw_history_master_list(
                ui,
                &filtered_indices,
                body_w,
                list_h,
                en,
                &surface,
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
                &surface,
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
        panel_action
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_history_master_list(
        &mut self,
        ui: &mut egui::Ui,
        filtered_indices: &[usize],
        avail_w: f32,
        max_h: f32,
        en: bool,
        surface: &crate::ui_appearance::ModernSurface,
        pending_draft_cmd: &mut Option<String>,
        pending_copy_text: &mut Option<String>,
    ) {
        let mut clicked_id: Option<Uuid> = None;
        let dark = ui.visuals().dark_mode;
        let base_font = self.config.ui_font_size;
        let small_font = (base_font - 1.5).max(10.0);
        let tiny_font = (base_font - 2.2).max(9.5);
        let density_scale = surface.density.scale;
        let err_red = if dark {
            Color32::from_rgb(248, 113, 113)
        } else {
            Color32::from_rgb(185, 28, 28)
        };
        let subtle_border = surface.border;

        let cols = TableCols::compute(avail_w);
        let table_w = (avail_w - 2.0).max(160.0);
        let card_r = surface.corners.card;
        let header_v_pad = (6.0 * density_scale).round() as i8;
        let row_v_pad = (6.0 * density_scale).round() as i8;
        let cell_h = (34.0 * density_scale).clamp(28.0, 44.0);

        egui::Frame::NONE
            .fill(surface.card_bg)
            .stroke(surface.border)
            .corner_radius(card_r)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                // Clean table column header
                egui::Frame::NONE
                    .fill(surface.card_header_bg)
                    .corner_radius(egui::CornerRadius {
                        nw: card_r,
                        ne: card_r,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 12,
                        top: header_v_pad,
                        bottom: header_v_pad,
                    })
                    .show(ui, |ui| {
                        ui.set_width((table_w - 22.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = cols.gap;
                            cell_left(ui, cols.time_w, 18.0, |ui| {
                                ui.label(
                                    RichText::new(format!("{} (UTC)", tr("时间")))
                                        .weak()
                                        .strong()
                                        .size(small_font),
                                );
                            });
                            cell_left(ui, cols.host_w, 18.0, |ui| {
                                ui.label(
                                    RichText::new(tr("主机")).weak().strong().size(small_font),
                                );
                            });
                            if cols.src_w > 0.0 {
                                cell_left(ui, cols.src_w, 18.0, |ui| {
                                    ui.label(
                                        RichText::new(tr("来源")).weak().strong().size(small_font),
                                    );
                                });
                            }
                            cell_left(ui, cols.cmd_w, 18.0, |ui| {
                                ui.label(
                                    RichText::new(tr("命令")).weak().strong().size(small_font),
                                );
                            });
                            cell_right(ui, cols.status_w, 18.0, |ui| {
                                ui.label(
                                    RichText::new(tr("状态 / 耗时"))
                                        .weak()
                                        .strong()
                                        .size(small_font),
                                );
                            });
                            if cols.actions_w > 0.0 {
                                cell_right(ui, cols.actions_w, 18.0, |ui| {
                                    ui.label(
                                        RichText::new(tr("操作")).weak().strong().size(small_font),
                                    );
                                });
                            }
                        });
                    });
                let (h_line, _) =
                    ui.allocate_exact_size(egui::vec2(table_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment(
                    [
                        egui::pos2(h_line.left(), h_line.center().y),
                        egui::pos2(h_line.right(), h_line.center().y),
                    ],
                    surface.subtle_stroke,
                );

                let list_h = (max_h - 34.0 * density_scale).max(60.0);
                egui::ScrollArea::vertical()
                    .id_salt("cmd_history_master_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (row_i, &idx) in filtered_indices.iter().enumerate() {
                                let rec = &self.cmd_history.records[idx];
                                let selected = self.cmd_history.selected_id == Some(rec.id);
                                let row_id = egui::Id::unique(("cmd_hist_row", rec.id));
                                let was_hovered =
                                    ui.ctx().read_response(row_id).is_some_and(|r| r.hovered());

                                let fill = if selected {
                                    surface.pill_active_bg
                                } else if was_hovered {
                                    surface.pill_bg
                                } else if rec.has_error_hint {
                                    Color32::from_rgba_unmultiplied(
                                        220,
                                        68,
                                        68,
                                        if dark { 18 } else { 12 },
                                    )
                                } else if row_i % 2 == 1 {
                                    surface
                                        .pill_bg
                                        .gamma_multiply(if dark { 0.45 } else { 0.55 })
                                } else {
                                    Color32::TRANSPARENT
                                };

                                let mut row_action_clicked = false;
                                let frame_resp = egui::Frame::NONE
                                    .fill(fill)
                                    .inner_margin(egui::Margin {
                                        left: 10,
                                        right: 12,
                                        top: row_v_pad,
                                        bottom: row_v_pad,
                                    })
                                    .show(ui, |ui| {
                                        ui.set_width((table_w - 22.0).max(120.0));
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 3.0;
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = cols.gap;
                                                cell_left(ui, cols.time_w, cell_h, |ui| {
                                                    let timestamp =
                                                        display_timestamp_ms(rec.timestamp_ms);
                                                    let mut parts = timestamp.split_whitespace();
                                                    let date = parts.next().unwrap_or_default();
                                                    let clock = parts.next().unwrap_or_default();
                                                    ui.vertical(|ui| {
                                                        ui.spacing_mut().item_spacing.y = 1.0;
                                                        ui.label(
                                                            RichText::new(clock)
                                                                .monospace()
                                                                .size((base_font - 1.0).max(11.0)),
                                                        );
                                                        ui.label(
                                                            RichText::new(date)
                                                                .monospace()
                                                                .size(tiny_font)
                                                                .weak(),
                                                        );
                                                    })
                                                    .response
                                                    .on_hover_text(timestamp);
                                                });
                                                cell_left(ui, cols.host_w, cell_h, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&rec.host_label)
                                                                .size((base_font - 0.8).max(11.0))
                                                                .strong()
                                                                .color(
                                                                    ui.visuals()
                                                                        .strong_text_color(),
                                                                ),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                                if cols.src_w > 0.0 {
                                                    cell_left(ui, cols.src_w, cell_h, |ui| {
                                                        draw_source_pill(
                                                            ui, rec.source, en, surface, small_font,
                                                        );
                                                    });
                                                }
                                                let cmd_preview =
                                                    single_line_preview(&rec.command, 160);
                                                cell_left(ui, cols.cmd_w, cell_h, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(cmd_preview)
                                                                .monospace()
                                                                .size((base_font - 0.5).max(11.5))
                                                                .color(
                                                                    ui.visuals()
                                                                        .strong_text_color(),
                                                                ),
                                                        )
                                                        .truncate(),
                                                    )
                                                    .on_hover_ui(|ui| {
                                                        ui.set_max_width(560.0);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&rec.command)
                                                                    .monospace(),
                                                            )
                                                            .wrap(),
                                                        );
                                                    });
                                                });
                                                cell_right(ui, cols.status_w, cell_h, |ui| {
                                                    ui.vertical(|ui| {
                                                        ui.spacing_mut().item_spacing.y = 1.0;
                                                        draw_status_pill(
                                                            ui,
                                                            rec,
                                                            dark,
                                                            small_font,
                                                            surface.corners.badge,
                                                        );
                                                        if let Some(ms) = rec.duration_ms {
                                                            ui.label(
                                                                RichText::new(display_duration_ms(
                                                                    ms,
                                                                ))
                                                                .size(tiny_font)
                                                                .monospace()
                                                                .weak(),
                                                            );
                                                        }
                                                    });
                                                });
                                                if cols.actions_w > 0.0 {
                                                    cell_right(ui, cols.actions_w, cell_h, |ui| {
                                                        ui.spacing_mut().item_spacing.x = 4.0;
                                                        ui.spacing_mut().button_padding =
                                                            egui::vec2(7.0, 2.0);
                                                        if ui
                                                            .add(row_action_btn(
                                                                tr("复制"),
                                                                surface,
                                                                subtle_border,
                                                                ui.visuals().text_color(),
                                                                small_font,
                                                            ))
                                                            .clicked()
                                                        {
                                                            *pending_copy_text =
                                                                Some(rec.command.clone());
                                                            row_action_clicked = true;
                                                        }
                                                        if ui
                                                            .add(row_action_btn(
                                                                tr("复制到终端"),
                                                                surface,
                                                                subtle_border,
                                                                ui.visuals().text_color(),
                                                                small_font,
                                                            ))
                                                            .on_hover_text(tr(
                                                                "复制到当前终端输入区，不自动回车",
                                                            ))
                                                            .clicked()
                                                        {
                                                            *pending_draft_cmd =
                                                                Some(rec.command.clone());
                                                            row_action_clicked = true;
                                                        }
                                                    });
                                                }
                                            });
                                        });
                                    });

                                let r = frame_resp.response.rect;
                                ui.painter().line_segment(
                                    [
                                        egui::pos2(r.left() + 6.0, r.bottom()),
                                        egui::pos2(r.right() - 6.0, r.bottom()),
                                    ],
                                    surface.subtle_stroke,
                                );
                                if selected || rec.has_error_hint {
                                    let bar_col = if selected { surface.accent } else { err_red };
                                    let bar = egui::Rect::from_min_max(
                                        egui::pos2(r.left() + 1.5, r.top() + 4.0),
                                        egui::pos2(r.left() + 4.5, r.bottom() - 4.0),
                                    );
                                    ui.painter().rect_filled(bar, 1.5, bar_col);
                                }

                                if !row_action_clicked {
                                    let interact = ui.interact(r, row_id, egui::Sense::click());
                                    if interact.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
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
        surface: &crate::ui_appearance::ModernSurface,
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
        let dark = ui.visuals().dark_mode;
        let base_font = self.config.ui_font_size;
        let small_font = (base_font - 1.5).max(10.0);
        let control_r = surface.corners.control;
        let subtle_border = surface.border;
        let err_red = if dark {
            Color32::from_rgb(248, 113, 113)
        } else {
            Color32::from_rgb(185, 28, 28)
        };

        egui::Frame::NONE
            .fill(surface.card_bg)
            .stroke(surface.border)
            .corner_radius(surface.corners.card)
            .inner_margin(egui::Margin::same(surface.density.card_padding.min(12)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cmd_history_detail_scroll")
                    .max_height((max_h - 24.0).max(80.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y =
                                (8.0 * surface.density.scale).round();

                            // Header bar
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tr("命令详情"))
                                        .size(base_font + 0.5)
                                        .strong()
                                        .color(ui.visuals().strong_text_color()),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let close_btn = ui
                                            .add(
                                                egui::Button::image(
                                                    composer_icons::image(
                                                        Icon::X,
                                                        ui.visuals().weak_text_color(),
                                                    )
                                                    .fit_to_exact_size(egui::vec2(13.0, 13.0)),
                                                )
                                                .fill(surface.pill_bg)
                                                .stroke(subtle_border)
                                                .corner_radius(control_r)
                                                .min_size(egui::vec2(24.0, 22.0)),
                                            )
                                            .on_hover_text(tr("收起详情，回到全宽列表"));
                                        if close_btn.clicked() {
                                            *close_detail = true;
                                        }
                                    },
                                );
                            });

                            // Host & badges row
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                ui.label(
                                    RichText::new(&rec.host_label)
                                        .size(base_font)
                                        .strong()
                                        .color(ui.visuals().strong_text_color()),
                                );
                                draw_source_pill(ui, rec.source, en, surface, small_font);
                                draw_status_pill(
                                    ui,
                                    rec,
                                    dark,
                                    small_font,
                                    surface.corners.badge,
                                );
                            });

                            ui.add(
                                egui::Label::new(
                                    RichText::new(&rec.host_key).size(small_font).weak(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&rec.host_key);

                            // Separate metadata rows keep long paths readable.
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(
                                    RichText::new(display_timestamp_ms(rec.timestamp_ms))
                                        .size(small_font)
                                        .monospace()
                                        .weak(),
                                );
                                if let Some(ms) = rec.duration_ms {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {}",
                                            tr("耗时"),
                                            display_duration_ms(ms)
                                        ))
                                        .size(small_font)
                                        .weak(),
                                    );
                                }
                                if let Some(ref cwd) = rec.cwd_hint {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("{}: {cwd}", tr("目录")))
                                                .size(small_font)
                                                .weak(),
                                        )
                                        .wrap(),
                                    );
                                }
                            });

                            if let (Some(cur_key), Some(cur_label)) =
                                (active_host_key, active_host_label)
                                && cur_key != rec.host_key
                            {
                                let warn_fg = if dark {
                                    Color32::from_rgb(251, 191, 36)
                                } else {
                                    Color32::from_rgb(161, 98, 7)
                                };
                                egui::Frame::NONE
                                    .fill(Color32::from_rgba_unmultiplied(
                                        217,
                                        119,
                                        6,
                                        if dark { 28 } else { 18 },
                                    ))
                                    .stroke(egui::Stroke::new(1.0, warn_fg.gamma_multiply(0.45)))
                                    .corner_radius(control_r)
                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.colored_label(
                                            warn_fg,
                                            if en {
                                                format!(
                                                    "Cross-host notice: recorded on `{}` vs active `{}`. Copy to Terminal will NOT press Enter.",
                                                    rec.host_label, cur_label
                                                )
                                            } else {
                                                format!(
                                                    "跨主机提示：原记录执行于「{}」，当前活动终端为「{}」；复制到终端不会自动回车。",
                                                    rec.host_label, cur_label
                                                )
                                            },
                                        );
                                    });
                            }

                            // Action bar
                            let action_h = (26.0 * surface.density.scale).clamp(24.0, 32.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                let primary_btn =
                                    super::settings_view::primary_button(&self.config, dark, tr("复制到终端"))
                                        .min_size(egui::vec2(0.0, action_h));
                                if ui
                                    .add(primary_btn)
                                    .on_hover_text(tr(
                                        "安全填入当前活动终端提示符，供修改确认后再回车（双击列表项亦可触发）",
                                    ))
                                    .clicked()
                                {
                                    *pending_draft_cmd = Some(rec.command.clone());
                                }
                                let detail_text_col = ui.visuals().text_color();
                                let secondary_btn = |label: &str| {
                                    egui::Button::new(
                                        RichText::new(label)
                                            .size((base_font - 1.0).max(11.0))
                                            .color(detail_text_col),
                                    )
                                    .fill(surface.pill_bg)
                                    .stroke(subtle_border)
                                    .corner_radius(control_r)
                                    .min_size(egui::vec2(0.0, action_h))
                                };
                                if ui
                                    .add(secondary_btn(tr("AI 排查")))
                                    .on_hover_text(tr(
                                        "将原主机身份、执行命令与输出摘要发送到 AI 对话面板",
                                    ))
                                    .clicked()
                                {
                                    *pending_ai_rec = Some(rec.clone());
                                }
                                if ui.add(secondary_btn(tr("复制命令"))).clicked() {
                                    *pending_copy_text = Some(rec.command.clone());
                                }
                                if !rec.output_excerpt.is_empty()
                                    && ui.add(secondary_btn(tr("复制输出"))).clicked()
                                {
                                    *pending_copy_text = Some(rec.output_excerpt.clone());
                                }
                            });

                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(tr("执行命令（已脱敏）"))
                                    .size(small_font)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            egui::Frame::NONE
                                .fill(surface.pill_bg)
                                .stroke(subtle_border)
                                .corner_radius(control_r)
                                .inner_margin(8.0)
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width() - 2.0).max(80.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&rec.command)
                                                .monospace()
                                                .size((base_font - 0.5).max(11.5))
                                                .color(ui.visuals().strong_text_color()),
                                        )
                                        .selectable(true)
                                        .wrap(),
                                    );
                                });

                            ui.label(
                                RichText::new(tr("关联输出快照 / 排查上下文（仅保存最后 1000 字）"))
                                    .size(small_font)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            egui::Frame::NONE
                                .fill(surface.pill_bg)
                                .stroke(subtle_border)
                                .corner_radius(control_r)
                                .inner_margin(8.0)
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width() - 2.0).max(80.0));
                                    if rec.output_excerpt.is_empty() {
                                        ui.weak(if !self.config.command_history.capture_output {
                                            tr("已在设置中关闭输出摘要保存")
                                        } else {
                                            tr("（无标准输出或正在等待输出静默结算）")
                                        });
                                    } else {
                                        let out_color = if rec.has_error_hint {
                                            err_red
                                        } else {
                                            ui.visuals().text_color()
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&rec.output_excerpt)
                                                    .monospace()
                                                    .size((base_font - 1.0).max(11.0))
                                                    .color(out_color),
                                            )
                                            .selectable(true)
                                            .wrap(),
                                        );
                                    }
                                });
                        });
                    });
            });
    }

    pub(super) fn draw_command_history_settings(&mut self, ui: &mut egui::Ui) {
        use super::settings_view::{
            settings_card, settings_card_divider, settings_page_header, settings_toggle_row,
        };
        let _ = settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::History,
            tr("本地命令历史与故障排查"),
            tr(
                "独立于远端服务器 history，在本地有界记录终端、rshell-cli、MCP 与 AI 执行过的命令及报错输出摘要。",
            ),
            None,
        );

        let config_snapshot = self.config.clone();
        let mut next = config_snapshot.command_history.clone();
        let mut toggle_changed = false;

        settings_card(ui, &config_snapshot, |ui| {
            if settings_toggle_row(
                ui,
                &config_snapshot,
                &mut next.enabled,
                tr("启用本地跨主机命令历史记录"),
                None,
            ) {
                toggle_changed = true;
            }
            settings_card_divider(ui, &config_snapshot);
            ui.add_enabled_ui(next.enabled, |ui| {
                if settings_toggle_row(
                    ui,
                    &config_snapshot,
                    &mut next.capture_output,
                    tr("保存命令输出摘要供问题排查（仅保存最后 1000 字，自动脱敏）"),
                    None,
                ) {
                    toggle_changed = true;
                }
                settings_card_divider(ui, &config_snapshot);
                if settings_toggle_row(
                    ui,
                    &config_snapshot,
                    &mut next.ignore_alt_screen,
                    tr("备用屏幕自动静默（vim / nano / less / htop / tmux 内部编辑零记录）"),
                    Some(tr("默认开启以防止 vim 编辑按键与 :wq 污染历史；若您经常在远端 tmux 内工作且希望记录内部按键，可临时关闭此项。")),
                ) {
                    toggle_changed = true;
                }
            });
            settings_card_divider(ui, &config_snapshot);
            ui.strong(tr("无回显口令与敏感凭据保护（强制开启）"));
            ui.weak(tr(
                "检测到无回显输入（如 sudo / ssh / passwd）时自动清零丢弃；命令行与输出中的密码参数、Token、URL 内嵌凭据与私钥块在落盘前自动遮盖。",
            ));
        });

        if toggle_changed {
            self.submit(
                Action::CommandHistory(next.clone()),
                super::Pending::SettingsUpdate,
            );
        }

        let mut save_clicked = false;
        let mut reset_clicked = false;
        let draft_snapshot = settings_card(ui, &config_snapshot, |ui| {
            ui.strong(tr("自定义忽略命令正则（每行一条）"));
            ui.weak(tr(
                "匹配整条命令（已剥离提示符）时跳过记录；# 开头为注释行。",
            ));
            ui.add_space(4.0);
            let snap = {
                let draft = self
                    .cmd_history
                    .patterns_draft
                    .get_or_insert_with(|| config_snapshot.command_history.ignore_patterns.clone());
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
            let is_dirty = snap != config_snapshot.command_history.ignore_patterns;
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                save_clicked = ui
                    .add_enabled(is_dirty, egui::Button::new(tr("保存忽略规则")))
                    .clicked();
                reset_clicked = ui.button(tr("恢复默认规则")).clicked();
            });
            snap
        });

        if save_clicked {
            let mut candidate = self.config.command_history.clone();
            candidate.ignore_patterns = draft_snapshot;
            match candidate.validate() {
                Ok(()) => {
                    self.cmd_history.patterns_error.clear();
                    self.submit(
                        Action::CommandHistory(candidate),
                        super::Pending::SettingsUpdate,
                    );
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
            self.submit(
                Action::CommandHistory(candidate),
                super::Pending::SettingsUpdate,
            );
        }

        let mut open_history = false;
        let mut ask_clear = false;
        let has_records =
            !self.cmd_history.records.is_empty() || self.cmd_history.last_stamp.is_some();
        let records_len = self.cmd_history.records.len();
        settings_card(ui, &config_snapshot, |ui| {
            ui.strong(tr("本地存储与清理"));
            ui.weak(format!(
                "{} command-history.db (SQLite WAL · {} {} {}, {} {} {})",
                tr("数据库文件："),
                tr("保留上限"),
                rshell_core::cmd_history::MAX_DB_RECORDS,
                tr("条"),
                tr("当前已加载"),
                records_len,
                tr("条")
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(tr("打开跨主机历史窗口")).clicked() {
                    open_history = true;
                }
                if ui
                    .add_enabled(
                        has_records,
                        egui::Button::new(
                            RichText::new(tr("清空全部本地历史…"))
                                .color(Color32::from_rgb(225, 85, 85)),
                        ),
                    )
                    .clicked()
                {
                    ask_clear = true;
                }
            });
        });
        if open_history {
            self.settings = false;
            self.open_and_focus_command_history();
        }
        if ask_clear {
            self.cmd_history.confirm_clear = true;
        }

        if self.cmd_history.confirm_clear {
            let mut do_clear = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("confirm_clear_cmd_history"))
                .frame(super::settings_view::modern_window_frame(
                    ui.ctx(),
                    &config_snapshot,
                ))
                .show(ui.ctx(), |ui| {
                    super::settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.set_width(380.0);
                    ui.heading(tr("清空本地跨主机命令历史？"));
                    ui.weak(tr(
                        "将删除本机保存的所有历史命令与输出排查快照（不影响远端服务器自身的 history 文件）。",
                    ));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let danger = egui::Button::new(
                            RichText::new(tr("确认清空"))
                                .strong()
                                .color(ui.visuals().error_fg_color),
                        );
                        if ui.add(danger).clicked() {
                            do_clear = true;
                        }
                        if ui.button(tr("取消")).clicked() {
                            cancel = true;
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

struct TableCols {
    time_w: f32,
    host_w: f32,
    src_w: f32,
    cmd_w: f32,
    status_w: f32,
    actions_w: f32,
    gap: f32,
}

impl TableCols {
    fn compute(avail_w: f32) -> Self {
        let inner_w = (avail_w - 30.0).max(160.0);
        if avail_w >= 900.0 {
            let gap = 8.0;
            let time_w = 76.0;
            let host_w = 124.0;
            let src_w = 66.0;
            let status_w = 114.0;
            let actions_w = 148.0;
            let fixed = time_w + host_w + src_w + status_w + actions_w + gap * 5.0;
            Self {
                time_w,
                host_w,
                src_w,
                cmd_w: (inner_w - fixed).max(96.0),
                status_w,
                actions_w,
                gap,
            }
        } else if avail_w >= 680.0 {
            let gap = 5.0;
            let time_w = 76.0;
            let host_w = 82.0;
            let src_w = 56.0;
            let status_w = 92.0;
            let actions_w = 142.0;
            let fixed = time_w + host_w + src_w + status_w + actions_w + gap * 5.0;
            Self {
                time_w,
                host_w,
                src_w,
                cmd_w: (inner_w - fixed).max(88.0),
                status_w,
                actions_w,
                gap,
            }
        } else {
            let gap = 6.0;
            let time_w = 76.0;
            let host_w = 70.0;
            let src_w = 0.0;
            let status_w = 68.0;
            let actions_w = 0.0;
            let fixed = time_w + host_w + status_w + gap * 3.0;
            Self {
                time_w,
                host_w,
                src_w,
                cmd_w: (inner_w - fixed).max(64.0),
                status_w,
                actions_w,
                gap,
            }
        }
    }

    #[cfg(test)]
    fn total_width(&self) -> f32 {
        let mut cols = 4usize; // time, host, cmd, status
        let mut sum = self.time_w + self.host_w + self.cmd_w + self.status_w;
        if self.src_w > 0.0 {
            sum += self.src_w;
            cols += 1;
        }
        if self.actions_w > 0.0 {
            sum += self.actions_w;
            cols += 1;
        }
        sum + self.gap * (cols.saturating_sub(1) as f32)
    }
}

fn cell_left(ui: &mut egui::Ui, width: f32, height: f32, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.set_max_size(egui::vec2(width, height));
            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
            add_contents(ui);
        },
    );
}

fn cell_right(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.set_max_size(egui::vec2(width, height));
            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
            add_contents(ui);
        },
    );
}

fn row_action_btn<'a>(
    label: &'a str,
    surface: &crate::ui_appearance::ModernSurface,
    stroke: egui::Stroke,
    fg: Color32,
    font_size: f32,
) -> egui::Button<'a> {
    egui::Button::new(RichText::new(label).size(font_size).color(fg))
        .wrap_mode(egui::TextWrapMode::Extend)
        .fill(surface.card_bg)
        .stroke(stroke)
        .corner_radius(surface.corners.badge)
        .min_size(egui::vec2(
            36.0,
            (21.0 * surface.density.scale).clamp(19.0, 26.0),
        ))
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

fn draw_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32, font_size: f32, radius: u8) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(radius)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(font_size).color(fg));
        });
}

fn draw_source_pill(
    ui: &mut egui::Ui,
    source: CommandSource,
    en: bool,
    surface: &crate::ui_appearance::ModernSurface,
    font_size: f32,
) {
    let label = if en {
        source.label_en()
    } else {
        source.label_zh()
    };
    let dark = ui.visuals().dark_mode;
    let (bg, fg) = match (source, dark) {
        (CommandSource::Cli, true) => (
            Color32::from_rgba_unmultiplied(56, 189, 248, 30),
            Color32::from_rgb(125, 211, 252),
        ),
        (CommandSource::Cli, false) => (
            Color32::from_rgba_unmultiplied(37, 99, 235, 20),
            Color32::from_rgb(29, 78, 216),
        ),
        (CommandSource::Mcp, true) => (
            Color32::from_rgba_unmultiplied(168, 85, 247, 32),
            Color32::from_rgb(216, 180, 254),
        ),
        (CommandSource::Mcp, false) => (
            Color32::from_rgba_unmultiplied(124, 58, 237, 20),
            Color32::from_rgb(109, 40, 217),
        ),
        (CommandSource::Ai, true) => (
            Color32::from_rgba_unmultiplied(16, 185, 129, 32),
            Color32::from_rgb(110, 231, 183),
        ),
        (CommandSource::Ai, false) => (
            Color32::from_rgba_unmultiplied(5, 150, 105, 20),
            Color32::from_rgb(4, 120, 87),
        ),
        (CommandSource::Paste | CommandSource::Manual, _) => {
            (surface.pill_bg, ui.visuals().weak_text_color())
        }
    };
    draw_pill(ui, label, bg, fg, font_size, surface.corners.badge);
}

fn draw_status_pill(
    ui: &mut egui::Ui,
    rec: &CommandRecord,
    dark: bool,
    font_size: f32,
    radius: u8,
) {
    if rec.has_error_hint {
        let label = match rec.exit_code {
            Some(code) if code != 0 => format!("Exit {code}"),
            _ => tr("疑似报错").to_string(),
        };
        draw_pill(
            ui,
            &label,
            Color32::from_rgba_unmultiplied(220, 38, 38, if dark { 38 } else { 20 }),
            if dark {
                Color32::from_rgb(248, 113, 113)
            } else {
                Color32::from_rgb(185, 28, 28)
            },
            font_size,
            radius,
        );
    } else if rec.is_tui {
        draw_pill(
            ui,
            tr("TUI 已静默"),
            Color32::from_rgba_unmultiplied(59, 130, 246, if dark { 34 } else { 20 }),
            if dark {
                Color32::from_rgb(147, 197, 253)
            } else {
                Color32::from_rgb(29, 78, 216)
            },
            font_size,
            radius,
        );
    } else if let Some(0) = rec.exit_code {
        draw_pill(
            ui,
            "Exit 0",
            Color32::from_rgba_unmultiplied(22, 163, 74, if dark { 32 } else { 20 }),
            if dark {
                Color32::from_rgb(74, 222, 128)
            } else {
                Color32::from_rgb(21, 128, 61)
            },
            font_size,
            radius,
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
        // Exercise long, unbroken arguments and multiline commands in both themes.
        app.cmd_history.records[0].command = format!(
            "curl --header 'X-Debug: {}' https://example.test/api\n  --retry 3",
            "long-argument".repeat(40)
        );
        app.cmd_history.records[0].has_error_hint = true;
        app.cmd_history.records[0].output_excerpt = "curl: connection refused".into();
        let first_id = app.cmd_history.records[0].id;
        for selected in [None, Some(first_id)] {
            app.cmd_history.selected_id = selected;
            for (width, dark) in [
                (960.0_f32, false),
                (320.0, false),
                (960.0, true),
                (320.0, true),
            ] {
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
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

    #[test]
    fn dragging_command_history_outside_workspace_pops_out_standalone_window() {
        let (_dir, ctx, mut app) = test_app();
        app.dock.ensure_tool_visible(DockItem::CommandHistory);
        assert!(app.dock.is_docked(DockItem::CommandHistory));
        assert!(!app.cmd_history.window_open);

        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 700.0));
        egui::DragAndDrop::set_payload(
            &ctx,
            crate::dock_layout::DockDragPayload {
                item: DockItem::CommandHistory,
                source_leaf: None,
            },
        );

        // Simulate dragging outside the workspace viewport (negative Y / outside window) and releasing.
        let outside_pos = egui::pos2(420.0, -30.0);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                events: vec![
                    egui::Event::PointerMoved(outside_pos),
                    egui::Event::PointerButton {
                        pos: outside_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                let _ = app.draw_dock_workspace(ui, &ctx, true, false);
            },
        );
        out.textures_delta.clear();

        assert!(app.cmd_history.window_open);
        assert!(!app.dock.is_visible(DockItem::CommandHistory));
    }

    #[test]
    fn floating_panel_resize_handle_controls_size_without_drift() {
        let (_dir, ctx, mut app) = test_app();
        let initial_rect =
            egui::Rect::from_min_size(egui::pos2(80.0, 80.0), egui::vec2(460.0, 340.0));
        app.dock.float_item(DockItem::CommandHistory, initial_rect);

        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 760.0));
        let run_frame = |app: &mut App, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = app.draw_dock_workspace(ui, &ctx, true, false);
                    });
                },
            );
            out.textures_delta.clear();
        };

        // Warmup frames so egui lays out the floating panel & registers resize handles.
        run_frame(&mut app, vec![]);
        run_frame(&mut app, vec![]);

        let rect_before = app
            .dock
            .floating
            .iter()
            .find(|p| p.item == DockItem::CommandHistory)
            .unwrap()
            .rect;
        let corner_resp = ctx
            .read_response(egui::Id::unique((
                "dock_float_resize_se",
                DockItem::CommandHistory,
            )))
            .expect("floating panel resize corner handle should be registered");
        let corner_start = corner_resp.rect.center();
        let corner_end = corner_start + egui::vec2(120.0, 80.0);

        // Hover -> Press -> Drag -> Release across frames (matches real pointer input).
        for events in [
            vec![egui::Event::PointerMoved(corner_start)],
            vec![egui::Event::PointerButton {
                pos: corner_start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(corner_end)],
            vec![egui::Event::PointerButton {
                pos: corner_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            run_frame(&mut app, events);
        }

        let rect_after = app
            .dock
            .floating
            .iter()
            .find(|p| p.item == DockItem::CommandHistory)
            .unwrap()
            .rect;
        assert!(
            rect_after.width() > rect_before.width() + 80.0,
            "expected width to grow from {}, got {} (corner_rect={:?})",
            rect_before.width(),
            rect_after.width(),
            corner_resp.rect
        );
        assert!(
            rect_after.height() > rect_before.height() + 40.0,
            "expected height to grow from {}, got {} (corner_rect={:?})",
            rect_before.height(),
            rect_after.height(),
            corner_resp.rect
        );

        // Subsequent idle frames must not drift the resized dimensions.
        for _ in 0..5 {
            run_frame(&mut app, vec![]);
        }
        let rect_stable = app
            .dock
            .floating
            .iter()
            .find(|p| p.item == DockItem::CommandHistory)
            .unwrap()
            .rect;
        assert!((rect_stable.width() - rect_after.width()).abs() <= 1.0);
        assert!((rect_stable.height() - rect_after.height()).abs() <= 1.0);
    }

    #[test]
    fn table_cols_never_overflow_across_widths() {
        for avail_w in [320.0_f32, 420.0, 679.0, 680.0, 899.0, 900.0, 960.0, 1400.0] {
            let cols = TableCols::compute(avail_w);
            assert!(
                cols.total_width() <= avail_w - 22.0,
                "avail_w={avail_w}, total={} exceeded usable width",
                cols.total_width()
            );
        }
    }
}
