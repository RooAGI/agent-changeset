#![allow(dead_code)]

use agent_changeset::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub project: PathBuf,
}

impl Fixture {
    pub fn new(files: &[(&str, &str)]) -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("my project");
        fs::create_dir(&project).unwrap();
        for (path, text) in files {
            write(&project, path, text);
        }
        Fixture { temp, project }
    }

    pub fn git(files: &[(&str, &str)]) -> Fixture {
        let fixture = Fixture::new(files);
        git(&fixture.project, &["init", "-q"]);
        git(&fixture.project, &["add", "-A"]);
        git(&fixture.project, &["commit", "-q", "--allow-empty", "-m", "first"]);
        fixture
    }

    pub fn options(&self) -> StoreOptions {
        StoreOptions::new(&self.project, self.temp.path().join("data"))
    }

    pub fn store(&self) -> Store {
        Store::open(self.options()).unwrap()
    }
}

pub fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

pub fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Every file and folder below `root` except `.git`, with file contents.
pub fn tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, folder: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if name == ".git" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_symlink() {
                found.insert(name, format!("-> {}", fs::read_link(&path).unwrap().display()));
            } else if meta.is_dir() {
                found.insert(name + "/", String::new());
                walk(root, &path, found);
            } else {
                found.insert(name, String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

pub fn clean(merge: Merge) -> Merged {
    match merge {
        Merge::Clean(merged) => merged,
        Merge::Conflicts(conflicts) => panic!("conflicts: {conflicts:?}"),
    }
}

pub fn landed(landing: Landing) -> Landed {
    match landing {
        Landing::Landed(landed) => landed,
        other => panic!("not landed: {other:?}"),
    }
}

pub fn paths(changes: &[Change]) -> Vec<&str> {
    changes.iter().map(|change| change.path.as_str()).collect()
}

pub fn sha256(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
pub fn link_folder(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
pub fn link_folder(target: &Path, link: &Path) {
    // `mklink` takes a slash for an option.
    let plain = |path: &Path| path.to_str().unwrap().replace('/', "\\");
    let done = Command::new("cmd").args(["/c", "mklink", "/J", &plain(link), &plain(target)]).output().unwrap();
    assert!(done.status.success(), "{done:?}");
}

/// A link between two folders of `root`, the way package managers make it:
/// relative, but on Windows a junction.
pub fn link_inside(root: &Path, link: &str, target: &str) {
    let up = "../".repeat(link.split('/').count() - 1);
    let target = if cfg!(windows) { root.join(target) } else { PathBuf::from(up + target) };
    link_folder(&target, &root.join(link));
}
