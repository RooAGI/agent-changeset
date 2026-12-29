//! The only code that runs git.
//!
//! [`Git`] works in the store's private repository. File contents are streamed
//! to it and read back byte for byte, so git never opens a project or task
//! folder itself, and no hook, filter or setting found there can run.
//! [`UserRepo`] asks the project's own repository a few read-only questions and
//! adds or removes task worktrees.

use crate::error::Context;
use crate::fsx::{self, Root};
use crate::scan::Entry;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

const LINK: &str = "120000";
const EXECUTABLE: &str = "100755";
const REGULAR: &str = "100644";

/// Variables that would point git at another repository or change what it does.
/// They are cleared, never set: all settings are passed as arguments.
const CLEARED: &[&str] = &[
    "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE", "GIT_PREFIX", "GIT_CONFIG",
    "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS", "GIT_ATTR_SOURCE", "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE", "GIT_GRAFT_FILE", "GIT_CEILING_DIRECTORIES", "GIT_DEFAULT_HASH",
    "GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_AUTHOR_DATE", "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL", "GIT_COMMITTER_DATE", "GIT_TRACE", "GIT_EXTERNAL_DIFF",
];

fn base_command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    for name in CLEARED {
        command.env_remove(name);
    }
    command
        .arg("--no-optional-locks")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn start_error(exe: &Path, error: io::Error) -> Error {
    Error::GitMissing(format!("{}: {error}", exe.display()))
}

struct Output {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

fn run(exe: &Path, command: &mut Command, input: &[u8]) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| start_error(exe, e))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let output = std::thread::scope(|scope| {
        scope.spawn(move || {
            // git reports the real problem if it stops reading early.
            let _ = stdin.write_all(input);
        });
        child.wait_with_output()
    })
    .context(|| "run git".into())?;
    Ok(Output {
        code: output.status.code(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    })
}

fn failed(command: &str, message: impl Into<String>) -> Error {
    Error::Git { command: command.to_string(), message: message.into() }
}

fn text(command: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| failed(command, "unexpected output"))
}

pub(crate) fn check_version(exe: &Path) -> Result<()> {
    let output = run(exe, base_command(exe).arg("version"), b"")?;
    if output.code != Some(0) {
        return Err(Error::GitMissing(output.stderr));
    }
    let version = text("version", output.stdout)?;
    let number = version.trim().trim_start_matches("git version ").to_string();
    let mut parts = number.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
    if (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < (2, 38) {
        return Err(Error::GitTooOld(number));
    }
    Ok(())
}

/// One file that differs between two commits. An empty oid means absent.
#[derive(Debug, Clone)]
pub(crate) struct Difference {
    pub path: String,
    pub before: Option<Blob>,
    pub after: Option<Blob>,
}

/// One version of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    /// The id git gives to these contents.
    pub oid: String,
    pub kind: BlobKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobKind {
    File,
    Executable,
    Link,
}

impl Blob {
    fn new(mode: &str, oid: &str) -> Result<Option<Blob>> {
        let kind = match mode {
            "000000" => return Ok(None),
            LINK => BlobKind::Link,
            EXECUTABLE => BlobKind::Executable,
            REGULAR => BlobKind::File,
            other => return Err(failed("diff-tree", format!("unexpected file mode {other}"))),
        };
        Ok(Some(Blob { oid: oid.to_string(), kind }))
    }
}

pub(crate) struct ConflictedFile {
    pub path: String,
    /// What git called it, such as `contents` or `modify/delete`.
    pub kinds: BTreeSet<String>,
    pub base: Option<Blob>,
    pub project: Option<Blob>,
    pub task: Option<Blob>,
}

pub(crate) struct Git {
    exe: PathBuf,
    dir: PathBuf,
}

impl Git {
    /// For reading a repository that `open` has made.
    pub fn existing(exe: &Path, dir: &Path) -> Git {
        Git { exe: exe.to_path_buf(), dir: dir.to_path_buf() }
    }

    /// Removes locks that a git process left behind when it was interrupted.
    /// Only for the holder of the store's lock: then none are in use, unless a
    /// git process has outlived the application that started it.
    pub fn clear_locks(&self) -> Result<()> {
        const LAST_WORDS: Duration = Duration::from_secs(2);
        let what = || "clear old locks of the private repository".to_string();
        let mut folders = vec![self.dir.join("refs")];
        let mut locks = Vec::new();
        for name in ["packed-refs.lock", "HEAD.lock", "config.lock", "gc.pid", "gc.pid.lock"] {
            locks.push(self.dir.join(name));
        }
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).context(what)? {
                let entry = entry.context(what)?;
                if entry.file_type().context(what)?.is_dir() {
                    folders.push(entry.path());
                } else if entry.path().extension().is_some_and(|extension| extension == "lock") {
                    locks.push(entry.path());
                }
            }
        }
        for lock in locks {
            let age = || std::fs::symlink_metadata(&lock).ok()?.modified().ok()?.elapsed().ok();
            // A process that is still there gets the time to finish.
            while age().is_some_and(|age| age < LAST_WORDS) {
                std::thread::sleep(Duration::from_millis(50));
            }
            match std::fs::remove_file(&lock) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e).context(what),
                _ => {}
            }
        }
        Ok(())
    }

    /// git flushes the files it writes, but not the folders it puts them in.
    pub fn flush(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        fsx::flush_tree(&self.dir, &self.dir).context(|| "flush the private repository".into())?;
        Ok(())
    }

    pub fn has(&self, oid: &str) -> bool {
        self.ok(["cat-file", "-e", oid], b"").is_ok()
    }

    /// The changed parts of two blobs, or git's note that they are binary.
    pub fn diff(&self, before: &str, after: &str) -> Result<String> {
        let out = self.ok(
            ["diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U3", before, after, "--"],
            b"",
        )?;
        let out = String::from_utf8_lossy(&out).into_owned();
        // The lines before that name blobs rather than files.
        let start = out.find("\n@@").map(|at| at + 1).or_else(|| out.find("\nBinary").map(|at| at + 1));
        Ok(start.map_or(String::new(), |start| out[start..].to_string()))
    }

    /// Records files given as path, execute bit and contents.
    pub fn import(&self, files: &[(&str, bool, &[u8])], reference: &str) -> Result<String> {
        let mut input = Vec::new();
        for (index, (_, _, bytes)) in files.iter().enumerate() {
            input.extend(format!("blob\nmark :{}\ndata {}\n", index + 1, bytes.len()).bytes());
            input.extend(*bytes);
            input.push(b'\n');
        }
        input.extend(
            format!("commit {reference}\nmark :{}\ncommitter agent-changeset <agent-changeset@localhost> 0 +0000\ndata 0\ndeleteall\n", files.len() + 1)
                .bytes(),
        );
        for (index, (path, executable, _)) in files.iter().enumerate() {
            let mode = if *executable { EXECUTABLE } else { REGULAR };
            input.extend(format!("M {mode} :{} {}\n", index + 1, quote(path)).bytes());
        }
        input.extend(format!("get-mark :{}\ndone\n", files.len() + 1).bytes());
        imported(self.ok(["fast-import", "--quiet", "--done", "--force"], &input)?)
    }

    pub fn open(exe: &Path, dir: &Path) -> Result<Git> {
        let git = Git { exe: exe.to_path_buf(), dir: dir.to_path_buf() };
        if !dir.join("HEAD").exists() {
            // git does not flush what `init` writes. Under another name until it
            // is on the disk, a power cut cannot leave half a repository.
            let new = Git { exe: exe.to_path_buf(), dir: dir.with_extension("new") };
            let what = || "create the private repository".to_string();
            fsx::remove_tree(&new.dir).context(what)?;
            new.ok(["init", "--quiet", "--template=", "--object-format=sha1"], b"")?;
            fsx::flush_tree(&new.dir, &new.dir)
                .and_then(|()| std::fs::rename(&new.dir, dir))
                .and_then(|()| fsx::flush_tree(dir, dir.parent().unwrap_or(dir)))
                .context(what)?;
        }
        // These outrank any .gitattributes in the project, so a file there
        // cannot choose how its neighbours are merged.
        let attributes = "* !merge -text -filter -ident !eol !working-tree-encoding !conflict-marker-size\n";
        let info = dir.join("info");
        let path = info.join("attributes");
        if std::fs::read(&path).ok().as_deref() != Some(attributes.as_bytes()) {
            std::fs::create_dir_all(&info)
                .and_then(|()| fsx::write_durable(&path, attributes.as_bytes()))
                .context(|| format!("write {}", path.display()))?;
        }
        Ok(git)
    }

    fn command(&self) -> Command {
        let mut command = base_command(&self.exe);
        command.arg("--no-replace-objects").arg("--git-dir").arg(&self.dir);
        // The person's own git settings must not change how we merge or store.
        for setting in [
            if cfg!(feature = "failpoints") { "core.fsync=none" } else { "core.fsync=all" },
            "core.attributesFile=/dev/null",
            "core.bare=true",
            "gc.auto=0",
            "maintenance.auto=false",
            "merge.conflictStyle=merge",
            "merge.renames=true",
            "merge.renormalize=false",
            "commit.gpgSign=false",
            "i18n.commitEncoding=UTF-8",
        ] {
            command.args(["-c", setting]);
        }
        command
    }

    fn ok<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(&self, args: I, input: &[u8]) -> Result<Vec<u8>> {
        let mut command = self.command();
        command.args(args);
        let name = subcommand(&command);
        let output = run(&self.exe, &mut command, input)?;
        match output.code {
            Some(0) => Ok(output.stdout),
            _ => Err(failed(&name, output.stderr)),
        }
    }

    pub fn set_ref(&self, name: &str, oid: &str) -> Result<()> {
        self.set_refs(&[(name, oid)])
    }

    /// Sets all of them, or none.
    pub fn set_refs(&self, refs: &[(&str, &str)]) -> Result<()> {
        let input: String = refs.iter().map(|(name, oid)| format!("update {name} {oid}\n")).collect();
        self.ok(["update-ref", "--stdin"], input.as_bytes()).map(drop)
    }

    /// Whether two commits hold the same files.
    pub fn same_tree(&self, a: &str, b: &str) -> Result<bool> {
        if a == b {
            return Ok(true);
        }
        let out = self.ok(["rev-parse", &format!("{a}^{{tree}}"), &format!("{b}^{{tree}}")], b"")?;
        let out = text("rev-parse", out)?;
        match out.lines().collect::<Vec<_>>()[..] {
            [a, b] => Ok(a == b),
            _ => Err(failed("rev-parse", "unexpected output")),
        }
    }

    /// Refs below `prefix`, which ends with '/', and the commits they name.
    pub fn refs(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let out = self.ok(["for-each-ref", "--format=%(refname) %(objectname)", prefix], b"")?;
        Ok(text("for-each-ref", out)?
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(name, oid)| (name.to_string(), oid.to_string()))
            .collect())
    }

    pub fn delete_refs(&self, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let input: String = names.iter().map(|name| format!("delete {name}\n")).collect();
        self.ok(["update-ref", "--stdin"], input.as_bytes()).map(drop)
    }

    pub fn collect_garbage(&self) -> Result<()> {
        self.ok(["reflog", "expire", "--expire=now", "--all"], b"")?;
        self.ok(["gc", "--quiet", "--prune=now"], b"").map(drop)
    }

    pub fn commit_tree(&self, tree: &str, parent: &str) -> Result<String> {
        let out = self.ok(
            ["-c", "user.name=agent-changeset", "-c", "user.email=agent-changeset@localhost",
             "commit-tree", tree, "-p", parent, "-m", "merge"],
            b"",
        )?;
        Ok(text("commit-tree", out)?.trim().to_string())
    }

    /// Paths in a commit, and whether each is executable.
    pub fn paths(&self, commit: &str) -> Result<BTreeMap<String, bool>> {
        let versions = self.versions(commit)?;
        Ok(versions.into_iter().map(|(path, blob)| (path, blob.kind == BlobKind::Executable)).collect())
    }

    pub fn versions(&self, commit: &str) -> Result<BTreeMap<String, Blob>> {
        let out = self.ok(["ls-tree", "-r", "-z", "--full-tree", commit], b"")?;
        let mut paths = BTreeMap::new();
        for line in text("ls-tree", out)?.split_terminator('\0') {
            let bad = || failed("ls-tree", "unexpected output");
            let (info, path) = line.split_once('\t').ok_or_else(bad)?;
            let info: Vec<&str> = info.split(' ').collect();
            let [mode, _, oid] = info[..] else { return Err(bad()) };
            paths.insert(path.to_string(), Blob::new(mode, oid)?.ok_or_else(bad)?);
        }
        Ok(paths)
    }

    pub fn differences(&self, from: &str, to: &str) -> Result<Vec<Difference>> {
        let out = self.ok(["diff-tree", "-r", "-z", "--raw", "--no-renames", "--no-abbrev", from, to], b"")?;
        let out = text("diff-tree", out)?;
        let bad = || failed("diff-tree", "unexpected output");
        let mut fields = out.split_terminator('\0');
        let mut list = Vec::new();
        while let Some(info) = fields.next() {
            let path = fields.next().ok_or_else(bad)?;
            let info: Vec<&str> = info.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, _] = info[..] else { return Err(bad()) };
            list.push(Difference {
                path: path.to_string(),
                before: Blob::new(old_mode, old)?,
                after: Blob::new(new_mode, new)?,
            });
        }
        Ok(list)
    }

    /// Records `files` of `root` as a commit named by `reference`.
    ///
    /// Fails with [`Error::Busy`] if a file changes while it is read.
    /// `modes` supplies the execute bit where the system has none.
    pub fn snapshot(
        &self,
        root: &Root,
        files: &[Entry],
        reference: &str,
        parent: Option<&str>,
        modes: &BTreeMap<String, bool>,
    ) -> Result<String> {
        let mut command = self.command();
        command
            .args(["fast-import", "--quiet", "--done", "--force"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| start_error(&self.exe, e))?;
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let errors = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).trim().to_string()
        });
        let mut stdin = BufWriter::with_capacity(1 << 16, child.stdin.take().expect("stdin is piped"));
        let sent = send_snapshot(&mut stdin, root, files, reference, parent, modes);
        if let Err(SendError::File(error)) = sent {
            // Without the closing "done", git discards what it was given.
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        drop(stdin);
        // One line, so git never waits for it to be read.
        let output = child.wait_with_output().context(|| "run git fast-import".into())?;
        let message = errors.join().unwrap_or_default();
        if !output.status.success() || sent.is_err() {
            return Err(failed("fast-import", message));
        }
        imported(output.stdout)
    }

    /// Merges two commits. Returns the merged tree, and the conflicts in it.
    /// `project` and `task` are ref names, which label conflict markers.
    pub fn merge(&self, project: &str, task: &str) -> Result<(String, Vec<ConflictedFile>)> {
        // Where a folder was renamed and part of it replaced by a link, git can
        // lose the link. It then lists a version without contents. Without its
        // guesses about renamed folders it does not.
        if let Some(merged) = self.merge_with("conflict", project, task)? {
            return Ok(merged);
        }
        self.merge_with("false", project, task)?
            .ok_or_else(|| failed("merge-tree", "git lost a file while merging"))
    }

    /// None if git lost a file.
    fn merge_with(
        &self,
        directory_renames: &str,
        project: &str,
        task: &str,
    ) -> Result<Option<(String, Vec<ConflictedFile>)>> {
        let mut command = self.command();
        command.args(["-c", &format!("merge.directoryRenames={directory_renames}")]);
        command.args(["merge-tree", "--write-tree", "-z", "--messages", project, task]);
        let output = run(&self.exe, &mut command, b"")?;
        if !matches!(output.code, Some(0 | 1)) {
            return Err(failed("merge-tree", output.stderr));
        }
        let out = text("merge-tree", output.stdout)?;
        let bad = || failed("merge-tree", "unexpected output");
        let mut fields = out.split('\0');
        let tree = fields.next().filter(|tree| tree.len() >= 40).ok_or_else(bad)?.to_string();
        if output.code == Some(0) {
            return Ok(Some((tree, Vec::new())));
        }
        let mut files: BTreeMap<String, ConflictedFile> = BTreeMap::new();
        let mut stages = Vec::new();
        for field in fields.by_ref() {
            if field.is_empty() {
                break;
            }
            let (info, path) = field.split_once('\t').ok_or_else(bad)?;
            let info: Vec<&str> = info.split(' ').collect();
            let [mode, oid, stage] = info[..] else { return Err(bad()) };
            let Some(blob) = Blob::new(mode, oid)? else { return Ok(None) };
            stages.push((path.to_string(), stage.to_string(), Some(blob)));
        }
        let mut messages = Vec::new();
        while let Some(count) = fields.next().filter(|count| !count.is_empty()) {
            let count: usize = count.trim().parse().map_err(|_| bad())?;
            let paths: Vec<String> = fields.by_ref().take(count).map(String::from).collect();
            let kind = fields.next().ok_or_else(bad)?;
            fields.next().ok_or_else(bad)?;
            // Some kinds have no space before the parenthesis.
            let kind = kind.strip_prefix("CONFLICT").map(|kind| kind.trim_start_matches([' ', '(']).trim_end_matches(')'));
            if let Some(kind) = kind {
                messages.push((paths, kind.to_string()));
            }
        }
        let new = |path: &str| ConflictedFile {
            path: path.to_string(),
            kinds: BTreeSet::new(),
            base: None,
            project: None,
            task: None,
        };
        for (path, stage, blob) in stages {
            let file = files.entry(path.clone()).or_insert_with(|| new(&path));
            match stage.as_str() {
                "1" => file.base = blob,
                "2" => file.project = blob,
                "3" => file.task = blob,
                _ => return Err(bad()),
            }
        }
        for (paths, kind) in messages {
            for path in paths {
                files.entry(path.clone()).or_insert_with(|| new(&path)).kinds.insert(kind.clone());
            }
        }
        if files.is_empty() {
            return Err(bad());
        }
        Ok(Some((tree, files.into_values().collect())))
    }

    pub fn blobs(&self) -> Result<BlobReader> {
        let mut command = self.command();
        command
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|e| start_error(&self.exe, e))?;
        let input = child.stdin.take().expect("stdin is piped");
        let output = BufReader::with_capacity(1 << 16, child.stdout.take().expect("stdout is piped"));
        Ok(BlobReader { child, input: Some(input), output })
    }
}

fn subcommand(command: &Command) -> String {
    let mut args = command.get_args().map(|arg| arg.to_string_lossy().into_owned());
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "-c" | "-C" | "--git-dir") {
            args.next();
        } else if !arg.starts_with("--") {
            return arg;
        }
    }
    String::new()
}

/// The commit `get-mark` named.
fn imported(out: Vec<u8>) -> Result<String> {
    let oid = text("fast-import", out)?.trim().to_string();
    if oid.len() < 40 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(failed("fast-import", "unexpected output"));
    }
    Ok(oid)
}

enum SendError {
    /// git stopped reading; its own message says why.
    Git,
    File(Error),
}

fn send_snapshot(
    git: &mut impl Write,
    root: &Root,
    files: &[Entry],
    reference: &str,
    parent: Option<&str>,
    modes: &BTreeMap<String, bool>,
) -> std::result::Result<(), SendError> {
    let to_git = |_: io::Error| SendError::Git;
    let reading = |path: &str, error: io::Error| {
        SendError::File(match error.kind() {
            // Deleted or replaced since the folder was listed.
            ErrorKind::NotFound | ErrorKind::InvalidInput => Error::Busy,
            _ => Error::Io { context: format!("read {path}"), source: error },
        })
    };
    let mut kinds = Vec::with_capacity(files.len());
    for (index, entry) in files.iter().enumerate() {
        let path = &entry.path;
        write!(git, "blob\nmark :{}\n", index + 1).map_err(to_git)?;
        if entry.link {
            let target = match root.state(path).map_err(|e| reading(path, e))? {
                fsx::FileState::Symlink { target } => target,
                _ => return Err(SendError::File(Error::Busy)),
            };
            write!(git, "data {}\n{target}\n", target.len()).map_err(to_git)?;
            kinds.push(LINK);
            continue;
        }
        let mut file = root.open_file(path).map_err(|e| reading(path, e))?;
        let before = file.metadata().map_err(|e| reading(path, e))?;
        let length = before.len();
        writeln!(git, "data {length}").map_err(to_git)?;
        let mut left = length;
        let mut buffer = [0u8; 1 << 16];
        while left > 0 {
            let want = left.min(buffer.len() as u64) as usize;
            let read = file.read(&mut buffer[..want]).map_err(|e| reading(path, e))?;
            if read == 0 {
                return Err(SendError::File(Error::Busy));
            }
            git.write_all(&buffer[..read]).map_err(to_git)?;
            left -= read as u64;
        }
        git.write_all(b"\n").map_err(to_git)?;
        let after = file.metadata().map_err(|e| reading(path, e))?;
        if after.len() != length || after.modified().ok() != before.modified().ok() {
            return Err(SendError::File(Error::Busy));
        }
        let executable = if cfg!(unix) {
            fsx::is_executable(&after)
        } else {
            modes.get(path).copied().unwrap_or(false)
        };
        kinds.push(if executable { EXECUTABLE } else { REGULAR });
    }
    // A fixed date: the same files always make the same commit.
    write!(
        git,
        "commit {reference}\nmark :{}\ncommitter agent-changeset <agent-changeset@localhost> 0 +0000\ndata 0\n",
        files.len() + 1
    )
    .map_err(to_git)?;
    if let Some(parent) = parent {
        writeln!(git, "from {parent}").map_err(to_git)?;
    }
    git.write_all(b"deleteall\n").map_err(to_git)?;
    for (index, (entry, mode)) in files.iter().zip(kinds).enumerate() {
        writeln!(git, "M {mode} :{} {}", index + 1, quote(&entry.path)).map_err(to_git)?;
    }
    write!(git, "get-mark :{}\ndone\n", files.len() + 1).and_then(|()| git.flush()).map_err(to_git)
}

pub(crate) fn quote(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => quoted.push_str(&format!("\\{:03o}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Reads file contents out of the private repository.
pub(crate) struct BlobReader {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl BlobReader {
    pub fn copy(&mut self, oid: &str, to: &mut impl Write) -> Result<()> {
        let what = || format!("read {oid} from the store");
        let input = self.input.as_mut().expect("open until dropped");
        writeln!(input, "{oid}").context(what)?;
        let mut header = String::new();
        self.output.read_line(&mut header).context(what)?;
        let size: u64 = header
            .strip_prefix(oid)
            .and_then(|rest| rest.trim().strip_prefix("blob "))
            .and_then(|size| size.parse().ok())
            .ok_or_else(|| failed("cat-file", format!("{oid} is missing from the store")))?;
        let copied = io::copy(&mut (&mut self.output).take(size), to).context(what)?;
        let mut newline = [0];
        self.output.read_exact(&mut newline).context(what)?;
        if copied != size {
            return Err(failed("cat-file", format!("{oid} is cut short")));
        }
        Ok(())
    }

    pub fn text(&mut self, oid: &str) -> Result<String> {
        let mut bytes = Vec::new();
        self.copy(oid, &mut bytes)?;
        text("cat-file", bytes)
    }
}

impl Drop for BlobReader {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The git repository the project folder itself is, if it is one.
pub(crate) struct UserRepo {
    exe: PathBuf,
    root: PathBuf,
    /// Where it keeps ignore rules that are not in the project.
    exclude: PathBuf,
}

impl UserRepo {
    /// None if `root` is not the top folder of a git working tree.
    pub fn find(exe: &Path, root: &Path) -> Result<Option<UserRepo>> {
        if std::fs::symlink_metadata(root.join(".git")).is_err() {
            return Ok(None);
        }
        let mut repo = UserRepo { exe: exe.to_path_buf(), root: root.to_path_buf(), exclude: PathBuf::new() };
        // Two lines, of which the first is empty in the top folder.
        let out = repo.output(root, ["rev-parse", "--show-prefix", "--git-path", "info/exclude"])?;
        let out = out.map(|out| String::from_utf8_lossy(&out).into_owned()).unwrap_or_default();
        let Some(("", exclude)) = out.split_once('\n').map(|(prefix, path)| (prefix.trim(), path)) else {
            return Ok(None);
        };
        repo.exclude = root.join(exclude.trim_end());
        Ok(Some(repo))
    }

    fn output<const N: usize>(&self, folder: &Path, args: [&str; N]) -> Result<Option<Vec<u8>>> {
        let mut command = base_command(&self.exe);
        command.arg("-C").arg(folder).args(args);
        let output = run(&self.exe, &mut command, b"")?;
        Ok((output.code == Some(0)).then_some(output.stdout))
    }

    fn ok(&self, folder: &Path, args: &[&OsStr]) -> Result<()> {
        let mut command = base_command(&self.exe);
        command.arg("-C").arg(folder).args(args);
        let name = subcommand(&command);
        let output = run(&self.exe, &mut command, b"")?;
        match output.code {
            Some(0) => Ok(()),
            _ => Err(failed(&name, output.stderr)),
        }
    }

    /// Files git tracks, which count as project files even when ignored.
    pub fn tracked(&self) -> Result<BTreeMap<String, bool>> {
        let out = self
            .output(&self.root, ["ls-files", "-s", "-z"])?
            .ok_or_else(|| failed("ls-files", "the project's git index could not be read"))?;
        let mut paths = BTreeMap::new();
        for line in out.split(|byte| *byte == 0).filter(|line| !line.is_empty()) {
            // Names that are not UTF-8 are reported by the scan.
            let Ok(line) = std::str::from_utf8(line) else { continue };
            let Some((info, path)) = line.split_once('\t') else { continue };
            if info.starts_with("160000") {
                return Err(Error::Unsupported(format!("{path} is a git submodule")));
            }
            paths.insert(path.to_string(), info.starts_with(EXECUTABLE));
        }
        Ok(paths)
    }

    /// Ignore rules kept outside the project's files, weakest first.
    pub fn outside_ignores(&self) -> Result<Vec<String>> {
        let mut files = Vec::new();
        // git itself knows where the home folder is.
        let default = "--default=~/.config/git/ignore";
        if let Some(path) =
            self.output(&self.root, ["config", "--type=path", default, "--get", "core.excludesFile"])?
        {
            files.push(PathBuf::from(String::from_utf8_lossy(&path).trim_end()));
        }
        files.push(self.exclude.clone());
        let mut lines = Vec::new();
        for file in files {
            if let Ok(text) = std::fs::read_to_string(file) {
                lines.extend(text.lines().map(String::from));
            }
        }
        Ok(lines)
    }

    pub fn has_commit(&self) -> Result<bool> {
        Ok(self.output(&self.root, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?.is_some())
    }

    /// Registers `folder` as a worktree at HEAD, without writing any files.
    pub fn add_worktree(&self, folder: &Path) -> Result<()> {
        let args = ["worktree", "add", "--quiet", "--detach", "--no-checkout"].map(OsStr::new);
        self.ok(&self.root, &[&args[..], &[folder.as_os_str(), OsStr::new("HEAD")]].concat())?;
        // `git status` in the task folder then compares with HEAD.
        self.ok(folder, &[OsStr::new("read-tree"), OsStr::new("HEAD")])
    }

    /// Forgets a worktree whose folder is already deleted.
    pub fn remove_worktree(&self, folder: &Path) -> Result<()> {
        let args = ["worktree", "remove", "--force", "--force"].map(OsStr::new);
        self.ok(&self.root, &[&args[..], &[folder.as_os_str()]].concat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_for_fast_import() {
        assert_eq!(quote("a b/é"), "\"a b/é\"");
        assert_eq!(quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\012d\"");
    }
}
