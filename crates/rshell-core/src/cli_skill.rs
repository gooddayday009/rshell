//! Built-in `rshell-cli` Agent Skill installer.
//!
//! Embeds the repository's `skills/rshell-cli` bundle at compile time so packaged
//! builds can deploy it into local AI tool skill directories with one click.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

pub const SKILL_DIR_NAME: &str = "rshell-cli";

const SKILL_MD: &str = include_str!("../../../skills/rshell-cli/SKILL.md");
const CLI_REFERENCE_MD: &str =
    include_str!("../../../skills/rshell-cli/references/cli-reference.md");
const SKILL_README_MD: &str = include_str!("../../../skills/rshell-cli/README.md");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkillTarget {
    /// Cross-tool standard directory (`~/.agents/skills/rshell-cli`), natively scanned by Codex and others.
    SharedAgents,
    /// OpenAI Codex CLI (`~/.codex/skills/rshell-cli`).
    Codex,
    /// Claude Code (`~/.claude/skills/rshell-cli`).
    ClaudeCode,
    /// Qoder IDE / CLI (`~/.qoder/skills/rshell-cli`).
    Qoder,
    /// Antigravity global directory (`~/.gemini/config/skills/rshell-cli`).
    Antigravity,
}

impl SkillTarget {
    pub const ALL: [Self; 5] = [
        Self::SharedAgents,
        Self::Codex,
        Self::ClaudeCode,
        Self::Qoder,
        Self::Antigravity,
    ];

    pub const DEFAULT_SELECTED: [Self; 4] = [
        Self::SharedAgents,
        Self::Codex,
        Self::ClaudeCode,
        Self::Qoder,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SharedAgents => "通用 (~/.agents)",
            Self::Codex => "Codex (~/.codex)",
            Self::ClaudeCode => "Claude Code (~/.claude)",
            Self::Qoder => "Qoder (~/.qoder)",
            Self::Antigravity => "Antigravity (~/.gemini)",
        }
    }

    /// Relative path under the user's home directory where this skill lives.
    pub fn relative_path(self) -> PathBuf {
        let mut path = PathBuf::new();
        match self {
            Self::SharedAgents => {
                path.push(".agents");
                path.push("skills");
            }
            Self::Codex => {
                path.push(".codex");
                path.push("skills");
            }
            Self::ClaudeCode => {
                path.push(".claude");
                path.push("skills");
            }
            Self::Qoder => {
                path.push(".qoder");
                path.push("skills");
            }
            Self::Antigravity => {
                path.push(".gemini");
                path.push("config");
                path.push("skills");
            }
        }
        path.push(SKILL_DIR_NAME);
        path
    }

    pub fn install_dir(self, home_dir: &Path) -> PathBuf {
        home_dir.join(self.relative_path())
    }
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub installed: Vec<(SkillTarget, PathBuf)>,
    pub failed: Vec<(SkillTarget, PathBuf, String)>,
}

/// Write the embedded `rshell-cli` skill bundle into each selected target directory under `home_dir`.
///
/// Only writes the three known bundle files (`SKILL.md`, `references/cli-reference.md`, `README.md`)
/// so any unrelated user files are untouched.
pub fn install_to_home(home_dir: &Path, targets: &[SkillTarget]) -> Result<InstallReport> {
    if targets.is_empty() {
        bail!("请至少选择一个目标 AI 工具目录");
    }
    if !home_dir.exists() {
        bail!("找不到用户主目录：{}", home_dir.display());
    }
    let mut report = InstallReport {
        installed: Vec::new(),
        failed: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for &target in targets {
        if !seen.insert(target) {
            continue;
        }
        let dir = target.install_dir(home_dir);
        match write_bundle(&dir) {
            Ok(()) => report.installed.push((target, dir)),
            Err(error) => report.failed.push((target, dir, format!("{error:#}"))),
        }
    }
    Ok(report)
}

fn write_bundle(skill_dir: &Path) -> Result<()> {
    let refs_dir = skill_dir.join("references");
    std::fs::create_dir_all(&refs_dir)
        .with_context(|| format!("无法创建目录 {}", refs_dir.display()))?;
    write_file(&skill_dir.join("SKILL.md"), SKILL_MD)?;
    write_file(&refs_dir.join("cli-reference.md"), CLI_REFERENCE_MD)?;
    write_file(&skill_dir.join("README.md"), SKILL_README_MD)?;
    Ok(())
}

fn write_file(path: &Path, contents: &str) -> Result<()> {
    std::fs::write(path, contents.as_bytes())
        .with_context(|| format!("无法写入文件 {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_embedded_skill_bundle_to_selected_targets_idempotently() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(&root).unwrap();

        let report = install_to_home(temp.path(), &SkillTarget::ALL).unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.installed.len(), SkillTarget::ALL.len());

        for (target, dir) in &report.installed {
            assert_eq!(dir, &target.install_dir(temp.path()));
            let skill = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
            assert!(
                skill.starts_with("---\nname: rshell-cli\n")
                    || skill.starts_with("---\r\nname: rshell-cli\r\n")
            );
            let reference =
                std::fs::read_to_string(dir.join("references").join("cli-reference.md")).unwrap();
            assert!(reference.contains("rshell-cli"));
            let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
            assert!(
                readme.contains("Codex")
                    && readme.contains("Claude Code")
                    && readme.contains("Qoder")
            );
        }

        // Preserve unrelated user files on re-apply.
        let codex_dir = SkillTarget::Codex.install_dir(temp.path());
        let custom_note = codex_dir.join("user-note.txt");
        std::fs::write(&custom_note, "keep me").unwrap();
        let second =
            install_to_home(temp.path(), &[SkillTarget::Codex, SkillTarget::Codex]).unwrap();
        assert_eq!(second.installed.len(), 1);
        assert!(second.failed.is_empty());
        assert_eq!(std::fs::read_to_string(&custom_note).unwrap(), "keep me");
    }

    #[test]
    fn rejects_empty_target_selection() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(&root).unwrap();
        assert!(install_to_home(temp.path(), &[]).is_err());
    }
}
