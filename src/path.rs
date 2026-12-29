//! Project-relative paths: always UTF-8, with `/` between names.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// Holds files while they are being swapped in. Never captured or landed.
pub(crate) const STAGE_DIR: &str = ".agent-changeset";

/// Whether some system would treat `name` as `.git`: macOS ignores certain
/// invisible characters and case; Windows also ignores trailing dots and
/// spaces and knows the short name `git~1`.
pub(crate) fn is_git_name(name: &str) -> bool {
    let visible: String = name
        .chars()
        .filter(|c| {
            !matches!(*c as u32, 0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff)
        })
        .collect();
    // NTFS: `.git::$INDEX_ALLOCATION` is the same folder.
    let base = visible.split(':').next().unwrap_or_default();
    let base = base.trim_end_matches([' ', '.']).to_ascii_lowercase();
    base == ".git" || base == "git~1"
}

pub(crate) fn check(path: &str) -> Result<()> {
    let bad = |reason| Err(Error::InvalidPath { path: path.to_string(), reason });
    if path.is_empty() {
        return bad("it is empty");
    }
    if path.contains('\0') {
        return bad("it contains a NUL character");
    }
    if cfg!(windows) && path.contains(['\\', ':']) {
        return bad("it contains a character Windows gives a special meaning");
    }
    for (index, name) in path.split('/').enumerate() {
        match name {
            "" => return bad("it is absolute or has an empty name"),
            "." | ".." => return bad("it contains '.' or '..'"),
            _ if is_git_name(name) => return bad("git's own files are never changed"),
            _ if index == 0 && name.eq_ignore_ascii_case(STAGE_DIR) => {
                return bad("this folder is reserved")
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(parent, _)| parent)
}

/// Whether `path` is `folder` or in it. Letter case does not count where disks
/// usually ignore it: another spelling would reach the same folder.
pub(crate) fn within(folder: &str, path: &str) -> bool {
    if cfg!(any(windows, target_vendor = "apple")) {
        return starts(&folder.to_lowercase(), &path.to_lowercase());
    }
    starts(folder, path)
}

fn starts(folder: &str, path: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Why landing a change needs someone's approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Sensitive {
    /// Runs in continuous integration.
    Ci,
    /// Runs when git or a package manager does something.
    Hook,
    /// Changes how git treats the project.
    GitSettings,
    /// Configures an agent, its tools or its instructions.
    AgentSettings,
    /// An editor or shell may run it when the folder is opened.
    EditorSettings,
    /// A symlink that leads outside the project.
    OutsideLink,
}

pub(crate) fn sensitive(path: &str, link_target: Option<&str>) -> Option<Sensitive> {
    if link_target.is_some_and(|target| leads_outside(path, target)) {
        return Some(Sensitive::OutsideLink);
    }
    let path = path.to_ascii_lowercase();
    let mut names = path.split('/');
    let first = names.next().unwrap_or_default();
    let second = names.next();
    let leaf = path.rsplit('/').next().unwrap_or_default();
    match first {
        ".github" if matches!(second, Some("workflows" | "actions")) => return Some(Sensitive::Ci),
        ".circleci" | ".buildkite" | ".gitlab" | ".gitlab-ci.yml" | ".travis.yml"
        | "azure-pipelines.yml" | "bitbucket-pipelines.yml" | "jenkinsfile" | ".woodpecker"
        | ".drone.yml" => return Some(Sensitive::Ci),
        ".husky" | ".githooks" | ".pre-commit-config.yaml" | "lefthook.yml" | ".lefthook.yml" => {
            return Some(Sensitive::Hook)
        }
        ".vscode" | ".idea" | ".devcontainer" | ".envrc" => return Some(Sensitive::EditorSettings),
        _ => {}
    }
    if path.split('/').any(|name| {
        matches!(name, ".claude" | ".codex" | ".cursor" | ".gemini" | ".roo" | ".agents")
    }) || matches!(leaf, ".mcp.json" | "agents.md" | "claude.md" | "gemini.md" | ".cursorrules")
    {
        return Some(Sensitive::AgentSettings);
    }
    if matches!(leaf, ".gitattributes" | ".gitmodules" | ".gitconfig") {
        return Some(Sensitive::GitSettings);
    }
    None
}

pub(crate) fn leads_outside(path: &str, target: &str) -> bool {
    let target = if cfg!(windows) { target.replace('\\', "/") } else { target.to_string() };
    if target.starts_with('/') || (cfg!(windows) && target.contains(':')) {
        return true;
    }
    let mut depth = path.split('/').count() as isize - 1;
    for name in target.split('/') {
        match name {
            "" | "." => {}
            ".." => depth -= 1,
            // A link to git's own files is as good as one leading out.
            name if is_git_name(name) => return true,
            _ => depth += 1,
        }
        if depth < 0 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_paths_that_leave_the_project_or_reach_git() {
        for path in [
            "", "/etc/passwd", "a//b", "a/", "../x", "a/../b", "./a", "a\0b", ".git", ".git/config",
            "sub/.GIT/hooks/x", ".git./config", "git~1/config", ".g\u{200c}it/config",
            ".git::$INDEX_ALLOCATION/config", ".agent-changeset/x", ".Agent-Changeset/x",
        ] {
            assert!(check(path).is_err(), "{path:?}");
        }
        for path in ["a", "a/b.txt", ".gitignore", ".github/x", "a/.agent-changeset", "git", "é/ü"] {
            assert!(check(path).is_ok(), "{path:?}");
        }
    }

    #[test]
    fn knows_what_is_in_a_folder() {
        assert!(within("a/b", "a/b") && within("a/b", "a/b/c"));
        assert!(!within("a/b", "a/bc") && !within("a/b", "a"));
        assert_eq!(within("a/b", "A/B/c"), cfg!(any(windows, target_vendor = "apple")));
    }

    #[test]
    fn flags_files_that_run_later() {
        assert_eq!(sensitive(".github/workflows/ci.yml", None), Some(Sensitive::Ci));
        assert_eq!(sensitive(".husky/pre-commit", None), Some(Sensitive::Hook));
        assert_eq!(sensitive("sub/.gitattributes", None), Some(Sensitive::GitSettings));
        assert_eq!(sensitive("sub/AGENTS.md", None), Some(Sensitive::AgentSettings));
        assert_eq!(sensitive(".vscode/tasks.json", None), Some(Sensitive::EditorSettings));
        assert_eq!(sensitive("src/main.rs", None), None);
        assert_eq!(sensitive(".github/README.md", None), None);
    }

    #[test]
    fn flags_links_that_lead_outside() {
        for (path, target) in [("a", "/etc"), ("a", "../x"), ("d/a", "../../x"), ("a", "b/../../c"), ("a", ".git/config")] {
            assert_eq!(sensitive(path, Some(target)), Some(Sensitive::OutsideLink), "{path} -> {target}");
        }
        for (path, target) in [("a", "b"), ("d/a", "../x"), ("d/a", "./b/c")] {
            assert_eq!(sensitive(path, Some(target)), None, "{path} -> {target}");
        }
    }
}
