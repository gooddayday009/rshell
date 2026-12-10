use super::*;

pub(super) fn shortcut_label(binding: &rshell_core::config::KeyBinding) -> String {
    let mut parts = Vec::new();
    if binding.ctrl {
        parts.push("Ctrl");
    }
    if binding.alt {
        parts.push("Alt");
    }
    if binding.shift {
        parts.push("Shift");
    }
    parts.push(match binding.key.as_str() {
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "PageUp" => "PageUp",
        "PageDown" => "PageDown",
        other => other,
    });
    parts.join("+")
}

fn is_modifier_key(key: egui::Key) -> bool {
    // egui reports modifier presses as regular key events; recording them would
    // end the capture on Ctrl/Shift before the actual key arrives.
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn session_search_setting_captures_saves_and_restores_default() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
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
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_shortcut_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap()
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let output = frame(&mut app, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|s| crate::composer_icons::find_text(&s.shape, "会话搜索").is_some())
        );
        click(&mut app, "Ctrl+Shift+R");
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::ALT,
            }],
        );
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.pending.is_empty() {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.message.is_empty(), "{}", app.message);
        };
        wait(&mut app);
        let custom = rshell_core::config::KeyBinding::new("S", true, true, false);
        assert_eq!(app.config.shortcuts.search_sessions, custom);
        assert_eq!(
            Config::load(&app.path).unwrap().shortcuts.search_sessions,
            custom
        );
        click(&mut app, "恢复默认快捷键");
        wait(&mut app);
        assert_eq!(
            Config::load(&app.path).unwrap().shortcuts.search_sessions,
            rshell_core::config::Shortcuts::default().search_sessions
        );
    }

    #[test]
    fn settings_window_navigation_and_key_capture_work() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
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
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| app.draw_settings(ctx),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut app, "快捷键");
        assert!(matches!(app.settings_page, SettingsPage::Shortcuts));
        assert!(
            frame(&mut app, vec![])
                .shapes
                .iter()
                .any(|s| { crate::composer_icons::find_text(&s.shape, "会话搜索").is_some() })
        );
        click(&mut app, "Ctrl+Shift+R");
        assert_eq!(app.shortcut_capture, Some(8));
        let modifier = |key, modifiers| {
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]
        };
        frame(
            &mut app,
            modifier(egui::Key::ControlLeft, egui::Modifiers::CTRL),
        );
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            modifier(
                egui::Key::ShiftLeft,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            ),
        );
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            modifier(egui::Key::R, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.config.shortcuts.search_sessions
            != rshell_core::config::KeyBinding::new("R", true, false, true)
        {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn keep_alive_default_saves_without_profiles_in_dark_narrow_view() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            true,
            false,
        )
        .unwrap();
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 440.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_connection_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        frame(&mut app, vec![]);
        for label in ["启用 TCP 保持活动", "保存保活设置"] {
            let output = frame(&mut app, vec![]);
            let bounds = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap()
                .visual_bounding_rect();
            assert!(ctx.content_rect().contains_rect(bounds));
            let pos = bounds.center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.config.default_keep_alive.tcp_enabled {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
        let loaded = Config::load(&app.path).unwrap();
        assert!(loaded.profiles.is_empty());
        assert!(loaded.default_keep_alive.tcp_enabled);
    }

    #[test]
    fn cli_and_shell_settings_clicks_persist_in_both_themes() {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-settings-tests");
        std::fs::create_dir_all(&root).unwrap();
        for light_theme in [false, true] {
            let temp = tempfile::tempdir_in(&root).unwrap();
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let mut app = App::new(
                &cc,
                Config {
                    light_theme,
                    ..Default::default()
                },
                temp.path().join("config.json"),
                runtime,
                true,
                false,
            )
            .unwrap();
            assert!(!app.config.cli_enabled);
            let frame = |app: &mut App, events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(500.0, 640.0),
                        )),
                        events,
                        focused: true,
                        ..Default::default()
                    },
                    |ui| {
                        app.draw_session_settings(ui);
                    },
                );
                output.textures_delta.clear();
                output
            };
            for enabled in [true, false] {
                let output = frame(&mut app, vec![]);
                let pos = output
                    .shapes
                    .iter()
                    .find_map(|s| crate::composer_icons::find_text(&s.shape, "启用命令行（CLI）"))
                    .unwrap()
                    .visual_bounding_rect()
                    .center();
                for pressed in [true, false] {
                    frame(
                        &mut app,
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    );
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while app.config.cli_enabled != enabled {
                    app.poll_store(&ctx);
                    assert!(Instant::now() < deadline, "{}", app.message);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(Config::load(&app.path).unwrap().cli_enabled, enabled);
            }
            use rshell_core::config::DefaultShell;
            assert_eq!(
                app.config.session_options.selected_shell(),
                DefaultShell::Builtin
            );
            for (current, choice, enabled) in [
                (
                    DefaultShell::Builtin.label(),
                    DefaultShell::GitBash.label(),
                    DefaultShell::GitBash,
                ),
                (
                    DefaultShell::GitBash.label(),
                    DefaultShell::PowerShell.label(),
                    DefaultShell::PowerShell,
                ),
                (
                    DefaultShell::PowerShell.label(),
                    DefaultShell::Builtin.label(),
                    DefaultShell::Builtin,
                ),
            ] {
                for label in [current, choice] {
                    let output = frame(&mut app, vec![]);
                    let pos = output
                        .shapes
                        .iter()
                        .filter_map(|s| crate::composer_icons::find_text(&s.shape, label))
                        .next_back()
                        .unwrap()
                        .visual_bounding_rect()
                        .center();
                    for pressed in [true, false] {
                        frame(
                            &mut app,
                            vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ],
                        );
                    }
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while app.config.session_options.selected_shell() != enabled {
                    app.poll_store(&ctx);
                    assert!(Instant::now() < deadline, "{}", app.message);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(
                    Config::load(&app.path)
                        .unwrap()
                        .session_options
                        .selected_shell(),
                    enabled
                );
            }
        }
    }

    #[test]
    fn captures_consumed_key_persists_and_triggers_terminal_search() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/shortcut-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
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
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        assert_eq!(
            app.config.shortcuts.search_terminal,
            rshell_core::config::KeyBinding::new("F", true, false, true)
        );
        app.shortcut_capture = Some(7);
        let key = || egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![key()],
                ..Default::default()
            },
            |ui| {
                // Reproduce a focused widget handling the shortcut before the picker.
                assert!(ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::A)));
                app.draw_shortcut_settings(ui);
            },
        );
        output.textures_delta.clear();
        assert!(app.shortcut_capture.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.config.shortcuts.search_terminal.key != "A" {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
        let config = Config::load(&app.path).unwrap();
        assert_eq!(
            config.shortcuts.search_terminal,
            rshell_core::config::KeyBinding::new("A", true, false, false)
        );
        let tab = &mut app.tabs[0];
        tab.connected = true;
        tab.focus = true;
        for events in [vec![], vec![key()]] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    crate::terminal_view::show(ui, tab, &config, true);
                },
            );
            output.textures_delta.clear();
        }
        assert!(tab.show_search);
        assert!(
            !tab.test_sent
                .iter()
                .any(|command| matches!(command, ssh::Command::Input(_)))
        );
    }

    #[test]
    fn appearance_settings_places_theme_mode_in_ui_section_and_toggles_terminal_aa() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/appearance-settings-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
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
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        assert!(app.config.terminal_antialiasing);
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;

        let frame = |app: &mut App, events| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 900.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| app.draw_settings(ctx),
            );
            output.textures_delta.clear();
            output
        };

        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let find_y = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect()
                .center()
                .y
        };
        let ui_section_y = find_y("界面显示");
        let dark_btn_y = find_y("深色界面");
        let light_btn_y = find_y("浅色界面");
        let terminal_section_y = find_y("终端显示");
        assert!(
            ui_section_y < dark_btn_y && dark_btn_y < terminal_section_y,
            "深色界面应位于界面显示区块内"
        );
        assert!(
            ui_section_y < light_btn_y && light_btn_y < terminal_section_y,
            "浅色界面应位于界面显示区块内"
        );

        // Scroll down inside the appearance settings area so the antialiasing checkbox is clickable.
        let scroll_pos = egui::pos2(600.0, 450.0);
        for _ in 0..4 {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(scroll_pos),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -160.0),
                        modifiers: egui::Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                    },
                ],
            );
        }

        for expected in [false, true] {
            let output = frame(&mut app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| {
                    crate::composer_icons::find_text(
                        &s.shape,
                        "启用文字抗锯齿（DirectWrite / LCD 次像素）",
                    )
                })
                .expect("终端抗锯齿开关应已绘制")
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.config.terminal_antialiasing != expected {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline, "{}", app.message);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                Config::load(&app.path).unwrap().terminal_antialiasing,
                expected
            );
        }
    }

    #[test]
    fn session_settings_applies_cli_skill_locally_in_background() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let fake_home = temp.path().join("home");
        std::fs::create_dir_all(&fake_home).unwrap();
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
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        app.cli_skill.home_override = Some(fake_home.clone());
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_session_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| crate::composer_icons::find_text(&s.shape, "一键应用 Skill 到本机"))
            .expect("missing apply skill button")
            .visual_bounding_rect()
            .center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.cli_skill.busy() || app.cli_skill.status.is_empty() {
            app.poll_cli_skill_install();
            assert!(Instant::now() < deadline, "{}", app.cli_skill.error);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.cli_skill.error.is_empty(), "{}", app.cli_skill.error);
        assert!(app.cli_skill.status.contains("4 个目录"));
        for target in rshell_core::cli_skill::SkillTarget::DEFAULT_SELECTED {
            assert!(target.install_dir(&fake_home).join("SKILL.md").is_file());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SettingsPage {
    Appearance,
    Shortcuts,
    Session,
    Connection,
    History,
    Ai,
    Mcp,
}

pub(super) struct CliSkillState {
    pub selected: [bool; rshell_core::cli_skill::SkillTarget::ALL.len()],
    pub home_override: Option<PathBuf>,
    job: Option<std::sync::mpsc::Receiver<Result<rshell_core::cli_skill::InstallReport, String>>>,
    pub status: String,
    pub status_detail: String,
    pub error: String,
}

impl Default for CliSkillState {
    fn default() -> Self {
        use rshell_core::cli_skill::SkillTarget;
        let selected =
            SkillTarget::ALL.map(|target| SkillTarget::DEFAULT_SELECTED.contains(&target));
        Self {
            selected,
            home_override: None,
            job: None,
            status: String::new(),
            status_detail: String::new(),
            error: String::new(),
        }
    }
}

impl CliSkillState {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn selected_targets(&self) -> Vec<rshell_core::cli_skill::SkillTarget> {
        rshell_core::cli_skill::SkillTarget::ALL
            .into_iter()
            .zip(self.selected)
            .filter_map(|(target, enabled)| enabled.then_some(target))
            .collect()
    }

    pub(super) fn poll(&mut self) {
        let result = match self.job.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                Some(Err(tr("后台安装任务意外中断").to_owned()))
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else {
            return;
        };
        self.job = None;
        self.status.clear();
        self.status_detail.clear();
        self.error.clear();
        match result {
            Ok(report) => {
                if !report.installed.is_empty() {
                    let labels: Vec<&str> = report
                        .installed
                        .iter()
                        .map(|(target, _)| tr(target.label()))
                        .collect();
                    self.status = if crate::i18n::is_en() {
                        format!(
                            "Applied to {} {}: {}",
                            report.installed.len(),
                            if report.installed.len() == 1 {
                                "directory"
                            } else {
                                "directories"
                            },
                            labels.join(", ")
                        )
                    } else {
                        format!(
                            "已应用到 {} 个目录：{}",
                            report.installed.len(),
                            labels.join("、")
                        )
                    };
                    self.status_detail = report
                        .installed
                        .iter()
                        .map(|(target, path)| format!("{}: {}", tr(target.label()), path.display()))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                if !report.failed.is_empty() {
                    self.error = report
                        .failed
                        .iter()
                        .map(|(target, path, err)| {
                            format!("{} ({}): {err}", tr(target.label()), path.display())
                        })
                        .collect::<Vec<_>>()
                        .join("；");
                }
            }
            Err(error) => {
                self.error = error;
            }
        }
    }
}

pub(super) fn dialog_style(ui: &mut egui::Ui, font_size: f32) {
    let style = ui.style_mut();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 32.0;
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(font_size + 1.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(font_size + 1.0),
    );
}

impl App {
    pub(super) fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        let mut open = true;
        let content_height = (ctx.content_rect().height() - 106.0).clamp(300.0, 520.0);
        let window = egui::Window::new(tr("设置"))
            .id(egui::Id::unique("app_settings"))
            .open(&mut open)
            .collapsible(false)
            .default_size([(ctx.content_rect().width() - 64.0).clamp(680.0, 880.0), content_height])
            .max_height(ctx.content_rect().height() - 20.0)
            .min_width(680.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                dialog_style(ui, self.config.ui_font_size);
                let palette = crate::ui_appearance::colors(&self.config, !self.config.light_theme);
                ui.horizontal_top(|ui| {
                    egui::Frame::new()
                        .fill(crate::ui_appearance::color(palette.sidebar))
                        .corner_radius(8.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                        ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.set_min_height(content_height - 16.0);
                        for (page, title) in [
                            (SettingsPage::Appearance, tr("外观与终端")),
                            (SettingsPage::Session, tr("会话")),
                            (SettingsPage::Connection, tr("连接与保活")),
                            (SettingsPage::Shortcuts, tr("快捷键")),
                            (SettingsPage::History, tr("命令历史")),
                            (SettingsPage::Ai, "AI"),
                            #[cfg(windows)]
                            (SettingsPage::Mcp, "MCP"),
                        ] {
                            let selected = self.settings_page == page;
                            let button = egui::Button::selectable(selected, title)
                                .corner_radius(6.0);
                            if ui.add_sized([144.0, 32.0], button).clicked() {
                                self.settings_page = page;
                            }
                        }
                        });
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                    #[cfg(windows)]
                    if self.settings_page == SettingsPage::Mcp {
                        ui.allocate_ui(egui::vec2(ui.available_width().max(480.0), content_height), |ui| {
                            self.draw_mcp_settings(ui);
                        });
                        return;
                    }
                    egui::ScrollArea::vertical().id_salt(("settings_content", self.settings_page)).max_height(content_height).show(ui, |ui| {
                        ui.set_min_width(480.0);
                        match self.settings_page {
                            SettingsPage::Appearance => {
                                ui.heading(tr("外观与终端"));
                                ui.weak(tr("调整当前窗口的界面外观与全部终端标签的显示方式。修改后自动保存。"));
                                ui.add_space(12.0);
                    {
                        use crate::i18n::tr;
                        use rshell_core::config::Language;
                        ui.strong(tr("界面语言"));
                        let mut language = self.config.language;
                        egui::ComboBox::from_id_salt("ui_language")
                            .selected_text(match language {
                                Language::Zh => "简体中文",
                                Language::En => "English",
                            })
                            .width(250.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut language, Language::Zh, "简体中文");
                                ui.selectable_value(&mut language, Language::En, "English");
                            });
                        if language != self.config.language {
                            crate::i18n::set_language(language);
                            self.submit(Action::Language(language), Pending::Update);
                        }
                        ui.weak(tr("切换后立即生效；未收录翻译的文字保持简体中文。"));
                        ui.add_space(12.0);
                    }
                    ui.strong(tr("界面显示"));
                    ui.horizontal(|ui| {
                        for (label, light) in [(tr("深色界面"), false), (tr("浅色界面"), true)] {
                            if ui.add(egui::Button::selectable(self.config.light_theme == light, label)).clicked() {
                                self.submit(
                                    Action::Preferences {
                                        font_size: None,
                                        terminal_font: None,
                                        terminal_theme: None,
                                        terminal_antialiasing: None,
                                        light_theme: Some(light),
                                        copy_on_select: None,
                                        trim_paste: None,
                                    },
                                    Pending::Update,
                                );
                            }
                        }
                    });
                    ui.label(tr("配色主题"));
                    let palette_name = crate::ui_appearance::PALETTES.iter().find(|(palette, _, _)| *palette == self.config.ui_palette).unwrap().1;
                    egui::ComboBox::from_id_salt("ui_palette").selected_text(tr(palette_name)).width(250.0).show_ui(ui, |ui| {
                        for (palette, label, preview) in crate::ui_appearance::PALETTES {
                            ui.horizontal(|ui| {
                                ui.colored_label(crate::ui_appearance::color(*preview), "●");
                                if ui.selectable_label(self.config.ui_palette == *palette, tr(label)).clicked() {
                                    self.submit(Action::UiAppearance { font: None, font_size: None, zoom: None, palette: Some(*palette), custom_colors: None }, Pending::Update);
                                }
                            });
                        }
                    });
                    if self.config.ui_palette == rshell_core::config::UiPalette::Custom {
                        let mut colors = self.config.custom_ui_colors.clone();
                        let mut changed = false;
                        for (label, value) in [
                            (tr("背景"), &mut colors.background),
                            (tr("文字"), &mut colors.foreground),
                            (tr("强调色"), &mut colors.primary),
                            (tr("边框"), &mut colors.border),
                            (tr("侧栏"), &mut colors.sidebar),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(label);
                                changed |= ui.color_edit_button_srgb(value).changed();
                            });
                        }
                        if changed {
                            self.submit(Action::UiAppearance { font: None, font_size: None, zoom: None, palette: None, custom_colors: Some(colors) }, Pending::Update);
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label(tr("界面字体"));
                        egui::ComboBox::from_id_salt("ui_font")
                            .selected_text(match self.config.ui_font {
                                rshell_core::config::UiFont::Geist => "Geist",
                                rshell_core::config::UiFont::System => tr("系统中文字体"),
                            })
                            .show_ui(ui, |ui| {
                                for (font, label) in [
                                    (rshell_core::config::UiFont::Geist, "Geist"),
                                    (rshell_core::config::UiFont::System, tr("系统中文字体")),
                                ] {
                                    if ui.selectable_label(self.config.ui_font == font, label).clicked() {
                                        self.submit(Action::UiAppearance { font: Some(font), font_size: None, zoom: None, palette: None, custom_colors: None }, Pending::Update);
                                    }
                                }
                            });
                    });
                    ui.label(tr("界面字号"));
                    let mut ui_size = self.config.ui_font_size;
                    if ui
                        .add(egui::Slider::new(&mut ui_size, 10.0..=22.0).step_by(1.0))
                        .changed()
                    {
                        self.submit(Action::UiAppearance { font: None, font_size: Some(ui_size), zoom: None, palette: None, custom_colors: None }, Pending::Update);
                    }
                    ui.label(tr("界面缩放"));
                    let mut zoom = (self.config.ui_zoom * 100.0).round();
                    if ui.add(egui::Slider::new(&mut zoom, 75.0..=150.0).suffix("%")).changed() {
                        self.submit(Action::UiAppearance { font: None, font_size: None, zoom: Some(zoom / 100.0), palette: None, custom_colors: None }, Pending::Update);
                    }
                    ui.weak(tr("缩放作用于整个窗口，也会放大终端；终端字号可在下方单独调整。系统字体不可用时回退 Geist。"));
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.strong(tr("终端显示"));
                    ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                    ui.label(tr("字体"));
                    let font_name = crate::terminal_appearance::FONTS.iter().find(|(font, _, _)| *font == self.config.terminal_font).unwrap().1;
                    egui::ComboBox::from_id_salt("terminal_font").selected_text(font_name).width(250.0).show_ui(ui, |ui| {
                        for (font, label, _) in crate::terminal_appearance::FONTS {
                            let available = crate::terminal_appearance::font_available(*font);
                            let display_label = if available {
                                (*label).to_owned()
                            } else if crate::i18n::is_en() {
                                format!("{label} (not installed)")
                            } else {
                                format!("{label}（未安装）")
                            };
                            if ui.add_enabled(available, egui::Button::selectable(self.config.terminal_font == *font, display_label)).clicked() {
                                self.submit(Action::Preferences { font_size: None, terminal_font: Some(*font), terminal_theme: None, terminal_antialiasing: None, light_theme: None, copy_on_select: None, trim_paste: None }, Pending::Update);
                            }
                        }
                    });
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                    ui.label(tr("主题"));
                    let theme_name = crate::terminal_appearance::THEMES.iter().find(|(theme, _)| *theme == self.config.terminal_theme).unwrap().1;
                    egui::ComboBox::from_id_salt("terminal_theme").selected_text(theme_name).width(170.0).show_ui(ui, |ui| {
                        for (theme, label) in crate::terminal_appearance::THEMES {
                            if ui.selectable_label(self.config.terminal_theme == *theme, *label).clicked() {
                                self.submit(Action::Preferences { font_size: None, terminal_font: None, terminal_theme: Some(*theme), terminal_antialiasing: None, light_theme: None, copy_on_select: None, trim_paste: None }, Pending::Update);
                            }
                        }
                    });
                    });
                    });
                    ui.weak(tr("未安装的字体不可选；已有配置在字体缺失时回退 Geist Mono。中文使用系统字体回退。"));
                    ui.label(tr("终端字号"));
                    let mut size = self.config.font_size;
                    if ui
                        .add(egui::Slider::new(&mut size, 10.0..=32.0).step_by(1.0))
                        .changed()
                    {
                        self.submit(
                            Action::Preferences {
                                font_size: Some(size),
                                terminal_font: None,
                                terminal_theme: None,
                                terminal_antialiasing: None,
                                light_theme: None,
                                copy_on_select: None,
                                trim_paste: None,
                            },
                            Pending::Update,
                        );
                    }
                    let mut antialiasing = self.config.terminal_antialiasing;
                    if ui
                        .checkbox(
                            &mut antialiasing,
                            tr("启用文字抗锯齿（DirectWrite / LCD 次像素）"),
                        )
                        .changed()
                    {
                        self.submit(
                            Action::Preferences {
                                font_size: None,
                                terminal_font: None,
                                terminal_theme: None,
                                terminal_antialiasing: Some(antialiasing),
                                light_theme: None,
                                copy_on_select: None,
                                trim_paste: None,
                            },
                            Pending::Update,
                        );
                    }
                    ui.weak(tr("默认开启。使用 Windows DirectWrite / LCD 次像素渲染提升清晰度；关闭后回退为常规渲染。"));
                    ui.add_space(12.0);
                    ui.strong(tr("终端配色预览"));
                    ui.weak(tr("主题影响默认色和 ANSI 16 色；应用界面明暗单独设置，远端真彩色保持原样。"));
                    let (background, foreground, ansi) = crate::terminal_appearance::colors(self.config.terminal_theme);
                    egui::Frame::new().fill(egui::Color32::from_rgb(background[0], background[1], background[2])).inner_margin(10.0).show(ui, |ui| {
                        ui.label(egui::RichText::new("RShell  ~/project  $ ls -la").font(crate::terminal_appearance::font_id(self.config.terminal_font, self.config.font_size)).color(egui::Color32::from_rgb(foreground[0], foreground[1], foreground[2])));
                        ui.horizontal_wrapped(|ui| {
                            for (index, name) in ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"].iter().enumerate() {
                                let rgb = ansi[index];
                                let mut text = egui::RichText::new(*name).monospace().color(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                                if index == 0 { text = text.background_color(egui::Color32::from_gray(100)); }
                                ui.label(text);
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (index, name) in ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"].iter().enumerate() {
                                let rgb = ansi[index + 8];
                                ui.label(egui::RichText::new(*name).monospace().color(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])));
                            }
                        });
                    });
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.strong(tr("复制与粘贴"));
                    let mut copy = self.config.copy_on_select;
                    if ui.checkbox(&mut copy, tr("选定文本后自动复制到剪贴板")).changed() {
                        self.submit(Action::Preferences { font_size: None, terminal_font: None, terminal_theme: None, terminal_antialiasing: None, light_theme: None, copy_on_select: Some(copy), trim_paste: None }, Pending::Update);
                    }
                    let mut trim = self.config.trim_paste;
                    if ui.checkbox(&mut trim, tr("粘贴时自动删除尾部换行和空白")).changed() {
                        self.submit(Action::Preferences { font_size: None, terminal_font: None, terminal_theme: None, terminal_antialiasing: None, light_theme: None, copy_on_select: None, trim_paste: Some(trim) }, Pending::Update);
                    }
                    ui.label(tr("清理后仍包含多行的内容，需要确认后粘贴。"));
                    ui.separator();
                    ui.strong(tr("配置与使用说明"));
                    ui.label(tr("配置文件"));
                    ui.add(egui::Label::new(self.path.display().to_string()).wrap());
                    ui.horizontal(|ui| {
                        ui.label(tr("终端回看上限"));
                        if self.smoke && std::env::args().any(|a| a == "--smoke-history-settings") { ui.scroll_to_cursor(Some(egui::Align::Center)); }
                        let draft = self.scrollback_draft.get_or_insert(self.config.scrollback_lines);
                        ui.add(egui::DragValue::new(draft).range(0..=rshell_core::config::MAX_SCROLLBACK_LINES).speed(100).suffix(tr(" 行")));
                        let lines = *draft;
                        if ui.add_enabled(lines != self.config.scrollback_lines, egui::Button::new(tr("应用"))).clicked() {
                            self.submit(Action::ScrollbackLines(lines), Pending::Update);
                        }
                    });
                    ui.weak(tr("范围 0–100000 行，0 表示不保留回看。应用到全部终端并保存；降低上限会丢弃超出的旧历史。行数越多，内存占用越大。"));
                    ui.label(tr("Shift + 鼠标可强制选择文本。"));
                    ui.separator();

                            }
                            SettingsPage::Connection => self.draw_connection_settings(ui),
                            SettingsPage::Shortcuts => self.draw_shortcut_settings(ui),
                            SettingsPage::Session => self.draw_session_settings(ui),
                            SettingsPage::History => self.draw_command_history_settings(ui),
                            SettingsPage::Ai => self.draw_ai_settings(ui),
                            SettingsPage::Mcp => {}
                        }
                    });
                    });
                });
            });
        // 未修改任何内容时，点击设置窗口以外的区域自动关闭。
        if open
            && self.settings_page != SettingsPage::Mcp
            && let Some(window) = window
        {
            let scrollback_dirty = self
                .scrollback_draft
                .is_some_and(|lines| lines != self.config.scrollback_lines);
            let keep_alive_dirty = self.keep_alive_draft.as_ref().is_some_and(
                |(target, inherit, draft)| match target {
                    None => *draft != self.config.default_keep_alive,
                    Some(id) => self
                        .config
                        .profiles
                        .iter()
                        .find(|p| p.id == *id)
                        .is_some_and(|p| match &p.keep_alive {
                            None => !*inherit,
                            Some(saved) => *inherit || draft != saved,
                        }),
                },
            );
            let claude_dirty = self
                .claude_draft
                .as_ref()
                .is_some_and(|draft| *draft != self.config.ai.claude);
            let blocklist_dirty = self.ai_blocklist_draft.as_ref().is_some_and(|draft| {
                let commands: Vec<String> = draft
                    .lines()
                    .map(|line| line.trim().to_ascii_lowercase())
                    .filter(|line| !line.is_empty())
                    .collect();
                commands != self.config.ai.blocked_commands
            });
            let history_patterns_dirty = self
                .cmd_history
                .patterns_draft
                .as_ref()
                .is_some_and(|draft| *draft != self.config.command_history.ignore_patterns);
            let dirty = scrollback_dirty
                || keep_alive_dirty
                || self.shortcut_capture.is_some()
                || claude_dirty
                || blocklist_dirty
                || history_patterns_dirty
                || self.cmd_history.confirm_clear
                || self.ai_editor.is_some()
                || self.ai_delete.is_some()
                || !self.pending.is_empty();
            let outside_click = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|pos| !window.response.rect.contains(pos))
            });
            if outside_click && !dirty && !egui::Popup::is_any_open(ctx) {
                open = false;
            }
        }
        self.settings = open;
        if !open {
            self.shortcut_capture = None;
            self.scrollback_draft = None;
            self.keep_alive_draft = None;
            self.claude_draft = None;
            self.ai_blocklist_draft = None;
            self.cmd_history.patterns_draft = None;
            self.cmd_history.patterns_error.clear();
            self.cmd_history.confirm_clear = false;
        }
    }

    fn draw_shortcut_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("快捷键"));
        ui.weak(tr(
            "点击键位后按新组合键。需要 Ctrl 或 Alt；Esc 取消录入。修改后自动保存。",
        ));
        ui.add_space(12.0);
        let names = [
            "新建默认 Shell",
            "关闭当前标签",
            "上一个标签",
            "下一个标签",
            "上一个标签（备用）",
            "下一个标签（备用）",
            "复制终端选区",
            "查找终端内容",
            "会话搜索",
            "本地命令历史",
        ];
        let shortcuts = self.config.shortcuts.clone();
        let bindings = shortcuts.bindings();
        for (index, name) in names.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized([220.0, 32.0], egui::Label::new(tr(name)));
                let binding = bindings[index];
                let label = if self.shortcut_capture == Some(index) {
                    tr("请按快捷键…").into()
                } else {
                    shortcut_label(binding)
                };
                if ui
                    .add_sized([210.0, 32.0], egui::Button::new(label))
                    .clicked()
                {
                    self.shortcut_capture = Some(index);
                }
            });
        }
        ui.add_space(10.0);
        if ui.button(tr("恢复默认快捷键")).clicked() {
            self.shortcut_capture = None;
            self.submit(Action::Shortcuts(Default::default()), Pending::Update);
        }
        if let Some(index) = self.shortcut_capture
            && ui.ctx().current_pass_index() == 0
        {
            let pressed = ui.input(|input| {
                // Widgets may consume Ctrl+A, arrow keys and other shortcuts before
                // the picker is drawn. Capture the original event, not the leftovers.
                input.raw.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !is_modifier_key(*key) => Some((*key, *modifiers)),
                    egui::Event::Copy => Some((egui::Key::C, input.modifiers)),
                    egui::Event::Cut => Some((egui::Key::X, input.modifiers)),
                    egui::Event::Paste(_) => Some((egui::Key::V, input.modifiers)),
                    _ => None,
                })
            });
            if let Some((key, modifiers)) = pressed {
                if key == egui::Key::Escape {
                    self.shortcut_capture = None;
                } else if modifiers.ctrl || modifiers.alt {
                    let mut shortcuts = self.config.shortcuts.clone();
                    *shortcuts.binding_mut(index) = rshell_core::config::KeyBinding::new(
                        &format!("{key:?}"),
                        modifiers.ctrl,
                        modifiers.alt,
                        modifiers.shift,
                    );
                    if modifiers.ctrl
                        && !modifiers.shift
                        && matches!(key, egui::Key::C | egui::Key::V | egui::Key::X)
                    {
                        self.message = tr("Ctrl+C、Ctrl+V、Ctrl+X 已由终端输入和剪贴板保留").into();
                    } else if shortcuts.valid() {
                        if self.submit(Action::Shortcuts(shortcuts), Pending::Update) {
                            self.shortcut_capture = None;
                        }
                    } else {
                        self.message = tr("快捷键重复，或使用了 Enter、Tab 等保留按键").into();
                    }
                }
            }
        }
    }

    fn draw_session_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("会话"));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let mut enabled = self.config.cli_enabled;
            if ui.checkbox(&mut enabled, tr("启用命令行（CLI）")).changed() {
                self.submit(Action::CliEnabled(enabled), Pending::Update);
            }
            ui.add(crate::composer_icons::image(crate::composer_icons::Icon::Help, ui.visuals().weak_text_color()))
                .on_hover_text(tr("默认关闭，旧配置也保持关闭。开启后可从 rshell-cli 执行远端命令和 SFTP 同步，并读取已保存的会话凭据。关闭仅阻止新调用，不中止已运行的任务。此开关不是同一系统用户下的安全隔离边界。"));
        });
        ui.weak(tr("启用后可使用已保存的会话凭据；不开放网络监听端口。"));
        ui.add_space(4.0);
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::symmetric(10, 8))
            .corner_radius(6.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(tr("AI 工具 Skill（rshell-cli）"));
                    ui.add(crate::composer_icons::image(
                        crate::composer_icons::Icon::Help,
                        ui.visuals().weak_text_color(),
                    ))
                    .on_hover_text(tr(
                        "将内置的 rshell-cli Skill（SKILL.md、references/cli-reference.md、README.md）一键写入所选本机 AI 工具的 skills 目录。仅覆盖这 3 个文件，不影响目录中其他文件，也不会自动修改上方的 CLI 启用开关。",
                    ));
                });
                ui.horizontal_wrapped(|ui| {
                    for (index, target) in rshell_core::cli_skill::SkillTarget::ALL
                        .into_iter()
                        .enumerate()
                    {
                        ui.checkbox(&mut self.cli_skill.selected[index], tr(target.label()));
                    }
                });
                let busy = self.cli_skill.busy();
                let targets = self.cli_skill.selected_targets();
                let mut trigger_install = false;
                ui.horizontal_wrapped(|ui| {
                    let button = ui
                        .add_enabled(
                            !busy && !targets.is_empty(),
                            egui::Button::new(tr("一键应用 Skill 到本机")),
                        )
                        .on_disabled_hover_text(if busy {
                            tr("正在应用 Skill…")
                        } else {
                            tr("请至少选择一个目标 AI 工具目录")
                        });
                    if button.clicked() {
                        trigger_install = true;
                    }
                    if busy {
                        ui.spinner();
                        ui.weak(tr("正在应用 Skill…"));
                    } else if !self.cli_skill.status.is_empty() {
                        let ok_color = if ui.visuals().dark_mode {
                            Color32::from_rgb(74, 222, 128)
                        } else {
                            Color32::from_rgb(22, 163, 74)
                        };
                        let label = ui.colored_label(ok_color, &self.cli_skill.status);
                        if !self.cli_skill.status_detail.is_empty() {
                            label.on_hover_text(&self.cli_skill.status_detail);
                        }
                    }
                });
                if !self.cli_skill.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.cli_skill.error);
                }
                if trigger_install {
                    self.start_cli_skill_install(ui.ctx(), targets);
                }
            });
        ui.separator();
        ui.add_enabled_ui(false, |ui| {
            let mut enabled = true;
            ui.checkbox(&mut enabled, tr("在单一 RShell 窗口中打开多个会话"));
        });
        ui.weak(tr("当前版本通过同一窗口的标签页管理多个会话。"));
        let mut options = self.config.session_options.clone();
        use rshell_core::config::DefaultShell;
        let mut selected = options.selected_shell();
        ui.horizontal(|ui| {
            ui.label(tr("默认 Shell"));
            egui::ComboBox::from_id_salt("default-shell")
                .selected_text(tr(selected.label()))
                .show_ui(ui, |ui| {
                    for shell in [
                        DefaultShell::Builtin,
                        DefaultShell::GitBash,
                        DefaultShell::PowerShell,
                    ] {
                        ui.selectable_value(&mut selected, shell, tr(shell.label()));
                    }
                });
        });
        if selected != options.selected_shell() {
            self.submit(Action::DefaultShell(selected), Pending::Update);
        }
        ui.weak(tr(
            "用于启动页、新建标签和断开后回车。内置 rubash 不依赖 Git；Git Bash 需要本机安装。",
        ));
        if selected == DefaultShell::Builtin {
            ui.label(tr("程序路径：随 RShell 提供，无需配置"));
        } else {
            let saved = if selected == DefaultShell::GitBash {
                &options.git_bash_path
            } else {
                &options.powershell_path
            };
            let id = ui.make_persistent_id(("shell-path", selected as u8));
            let mut path = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| saved.clone());
            ui.horizontal(|ui| {
                ui.label(tr("程序路径"));
                let response = ui.add(
                    egui::TextEdit::singleline(&mut path)
                        .desired_width((ui.available_width() - 160.0).max(120.0))
                        .hint_text(tr("未检测到，可填写程序绝对路径")),
                );
                if response.changed() {
                    ui.data_mut(|data| data.insert_temp(id, path.clone()));
                }
                if ui.button(tr("保存路径")).clicked() {
                    self.submit(
                        Action::ShellPath {
                            shell: selected,
                            path: path.trim().to_owned(),
                        },
                        Pending::Update,
                    );
                    ui.data_mut(|data| data.remove::<String>(id));
                }
                if ui.button(tr("自动检测")).clicked() {
                    self.submit(Action::DetectShellPaths { replace: true }, Pending::Update);
                    ui.data_mut(|data| data.remove::<String>(id));
                }
            });
        }
        ui.checkbox(&mut options.confirm_exit, tr("退出 RShell 时确认断开连接"));
        ui.checkbox(
            &mut options.confirm_disconnect,
            tr("会话终止时确认断开连接"),
        );
        ui.checkbox(
            &mut options.clear_scrollback_on_close,
            tr("清除滚动缓冲区，当连接关闭"),
        );
        ui.checkbox(
            &mut options.auto_save_session,
            tr("自动将更改保存到当前会话文件"),
        );
        ui.weak(tr(
            "自动保存适用于已保存会话的“连接”操作；凭据变更仍需显式保存。",
        ));
        ui.checkbox(
            &mut options.remember_secret_by_default,
            tr("新建 SSH 会话默认记住密码 / 口令"),
        );
        ui.weak(tr(
            "只影响之后新建的 SSH 会话；保存会话时仍可单独取消勾选。",
        ));
        use rshell_core::store::SessionOption;
        for (field, before, after) in [
            (
                SessionOption::ConfirmExit,
                self.config.session_options.confirm_exit,
                options.confirm_exit,
            ),
            (
                SessionOption::ConfirmDisconnect,
                self.config.session_options.confirm_disconnect,
                options.confirm_disconnect,
            ),
            (
                SessionOption::ClearScrollbackOnClose,
                self.config.session_options.clear_scrollback_on_close,
                options.clear_scrollback_on_close,
            ),
            (
                SessionOption::AutoSaveSession,
                self.config.session_options.auto_save_session,
                options.auto_save_session,
            ),
            (
                SessionOption::RememberSecretByDefault,
                self.config.session_options.remember_secret_by_default,
                options.remember_secret_by_default,
            ),
        ] {
            if before != after {
                self.submit(Action::SessionOption(field, after), Pending::Update);
            }
        }
    }

    pub(super) fn start_cli_skill_install(
        &mut self,
        ctx: &egui::Context,
        targets: Vec<rshell_core::cli_skill::SkillTarget>,
    ) {
        if self.cli_skill.busy() {
            return;
        }
        let home_dir = self
            .cli_skill
            .home_override
            .clone()
            .or_else(|| directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()));
        let Some(home_dir) = home_dir else {
            self.cli_skill.status.clear();
            self.cli_skill.status_detail.clear();
            self.cli_skill.error = tr("无法定位当前用户主目录").into();
            return;
        };
        self.cli_skill.status.clear();
        self.cli_skill.status_detail.clear();
        self.cli_skill.error.clear();
        let (tx, rx) = std::sync::mpsc::channel();
        self.cli_skill.job = Some(rx);
        let ctx = ctx.clone();
        self.runtime.spawn_blocking(move || {
            let result = rshell_core::cli_skill::install_to_home(&home_dir, &targets)
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_cli_skill_install(&mut self) {
        self.cli_skill.poll();
    }

    fn draw_connection_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("保持活动状态"));
        ui.label(tr("SSH 会话默认使用全局设置，保存后在下次连接时生效。"));
        ui.add_space(12.0);
        let profiles = &self.config.profiles;
        let default = &self.config.default_keep_alive;
        let (target, inherit, draft) = self
            .keep_alive_draft
            .get_or_insert_with(|| (None, false, default.clone()));
        let previous = *target;
        let selected = profiles
            .iter()
            .find(|p| Some(p.id) == *target && p.protocol == Protocol::Ssh);
        if selected.is_none() {
            *target = None;
        }
        egui::ComboBox::from_id_salt("keep_alive_profile")
            .selected_text(selected.map_or(tr("全局默认"), |p| p.name.as_str()))
            .show_ui(ui, |ui| {
                ui.selectable_value(target, None, tr("全局默认"));
                for profile in profiles.iter().filter(|p| p.protocol == Protocol::Ssh) {
                    ui.selectable_value(
                        target,
                        Some(profile.id),
                        format!("{} · {}", profile.name, profile.endpoint()),
                    );
                }
            });
        if *target != previous {
            let settings = profiles
                .iter()
                .find(|p| Some(p.id) == *target)
                .and_then(|p| p.keep_alive.as_ref());
            *inherit = target.is_some() && settings.is_none();
            *draft = settings.unwrap_or(default).clone();
        }
        if target.is_some() {
            ui.checkbox(inherit, tr("使用全局默认"));
        }
        ui.add_space(12.0);
        let mut inherited = default.clone();
        let settings = if *inherit {
            &mut inherited
        } else {
            &mut *draft
        };
        ui.add_enabled_ui(!*inherit, |ui| {
            ui.checkbox(
                &mut settings.ssh_enabled,
                tr("连接会话期间发送保持活动状态消息"),
            );
            ui.add_enabled_ui(settings.ssh_enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("间隔："));
                    ui.add(
                        egui::DragValue::new(&mut settings.ssh_interval_secs)
                            .range(1..=86400)
                            .suffix(tr(" 秒")),
                    );
                });
            });
            ui.checkbox(&mut settings.idle_enabled, tr("网络空闲时发送字符串"));
            ui.add_enabled_ui(settings.idle_enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("间隔："));
                    ui.add(
                        egui::DragValue::new(&mut settings.idle_interval_secs)
                            .range(1..=86400)
                            .suffix(tr(" 秒")),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("字符串："));
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.idle_text)
                            .char_limit(1024)
                            .desired_width(180.0),
                    );
                });
                ui.label(tr(
                    "按 UTF-8 原样发送到远端终端，内容会明文保存，请勿填写秘密。",
                ));
            });
            ui.checkbox(&mut settings.tcp_enabled, tr("启用 TCP 保持活动"));
        });
        ui.small(tr("TCP 探测使用系统默认时间。"));

        ui.add_space(16.0);
        if ui.button(tr("保存保活设置")).clicked() {
            let action = match *target {
                Some(id) => Action::KeepAlive {
                    id,
                    settings: (!*inherit).then(|| draft.clone()),
                },
                None => Action::DefaultKeepAlive(draft.clone()),
            };
            self.submit(action, Pending::Update);
        }
    }
}
