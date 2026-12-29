use crate::error::Context;
use crate::fsx::{self, Copied, FileState, Root};
use crate::git::{self, Blob, BlobKind, Git, UserRepo};
use crate::history::{self, Action, Actor, FileChange, HistoryOptions, HistoryQuery, Log, Record, Seen};
use crate::links;
use crate::land::{blob_state, Applied, Changed, Direction, Lander, New, Plan, Recovery};
use crate::private;
use crate::path::{self, Sensitive, STAGE_DIR};
use crate::scan::{self, Entry, Limits, Rules, Scan, Skipped};
use crate::telemetry::{Note, Telemetry, TelemetryOptions};
use crate::state::{self, ChangesetState, Conflict, LandedAt, Status, LINKED_VERSION, STATE_VERSION};
use crate::{failpoint, Error, Result};
use cap_fs_ext::DirExt;
use ignore::gitignore::Gitignore;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FORMAT: &str = "agent-changeset store 1\n";
const CONFLICTS: &str = "conflicts";
/// A list of ignored files to copy into task folders, in the project itself.
const INCLUDE_FILE: &str = ".worktreeinclude";
const TRIES: u32 = 4;
/// Files that lock one task each, or a few that share a file. A fixed number, as
/// deleting a lock file that others wait for would break the lock.
const TASK_LOCKS: u8 = 64;
const LOCKS: &str = "locks";

/// The store's configuration. It can be read from a file: every field but the
/// first two has a default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreOptions {
    pub project_root: PathBuf,
    /// Private to the application; no task may read or write it.
    pub data_dir: PathBuf,
    /// Where task folders go. Defaults to `workspaces` in `data_dir`. Set it if
    /// tasks are kept out of `data_dir` by a sandbox.
    #[serde(default)]
    pub workspace_dir: Option<PathBuf>,
    /// The git program. Defaults to `git` on the PATH.
    #[serde(default)]
    pub git: Option<PathBuf>,
    /// More files to leave out of snapshots, in `.gitignore` syntax.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Ignored files to copy into task folders for the task's own use, in
    /// `.gitignore` syntax, besides those the project's `.worktreeinclude`
    /// lists. They are never captured or landed.
    #[serde(default)]
    pub include: Vec<String>,
    /// Folders a task shares with the project instead of getting its own copy,
    /// such as `node_modules`: exact paths, not patterns. Never captured or
    /// landed. On Windows the project must be on a local disk.
    ///
    /// The task gets a link, and **writing through it changes the project's
    /// folder**. This library cannot prevent that: a sandbox has to. Without one,
    /// use `include`.
    #[serde(default)]
    pub link: Vec<String>,
    /// Leave out common secrets, caches and system files. On by default.
    #[serde(default = "yes")]
    pub default_excludes: bool,
    /// For git projects, make task folders worktrees, so git works in them.
    /// This registers them in the project's `.git`. On by default.
    #[serde(default = "yes")]
    pub worktrees: bool,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub history: HistoryOptions,
    /// Where to report operations. Nothing is sent unless this is set.
    #[serde(default)]
    pub telemetry: Option<TelemetryOptions>,
}

fn yes() -> bool {
    true
}

impl StoreOptions {
    pub fn new(project_root: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        StoreOptions {
            project_root: project_root.into(),
            data_dir: data_dir.into(),
            workspace_dir: None,
            git: None,
            exclude: Vec::new(),
            include: Vec::new(),
            link: Vec::new(),
            default_excludes: true,
            worktrees: true,
            limits: Limits::default(),
            history: HistoryOptions::default(),
            telemetry: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    /// Set if landing this needs approval, and why.
    pub sensitive: Option<Sensitive>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capture {
    /// Everything the task changed since its base.
    pub changes: Vec<Change>,
    /// Paths in the task folder that were not captured, though no
    /// `.gitignore` excludes them.
    pub skipped: Vec<Skipped>,
}

/// A clean merge. Valid until the changeset is captured with new changes,
/// merged again or landed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Merged {
    pub changeset: String,
    pub(crate) commit: String,
    /// What landing will change in the project.
    pub changes: Vec<Change>,
}

impl Merged {
    /// Names this merge, for storing it; see [`Changeset::merged`].
    pub fn token(&self) -> &str {
        &self.commit
    }
}

#[derive(Debug, Clone)]
pub enum Merge {
    Clean(Merged),
    /// The task folder holds the merge so far. Fix the files there, call
    /// [`Changeset::resolve`], and merge again.
    Conflicts(Vec<Conflict>),
}

#[derive(Debug, Clone, Default)]
pub struct LandOptions {
    /// Paths of sensitive changes that someone approved.
    pub approved: Vec<String>,
    /// Land even if other files of the project changed since the merge. The
    /// files being landed must be unchanged in any case.
    pub allow_unrelated_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Landed {
    pub changes: Vec<Change>,
    /// Copies of old versions a program was still writing to when they were
    /// replaced. Usually empty.
    pub rescued: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Landing {
    Landed(Landed),
    /// Nothing was landed: merge again.
    ProjectChanged(Changed),
    /// Nothing was landed: these changes need approval.
    NeedsApproval(Vec<Change>),
}

#[derive(Debug, Clone)]
pub enum Undo {
    Undone(Landed),
    /// Nothing was undone: these files were edited since.
    ProjectChanged(Changed),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangesetInfo {
    pub id: String,
    pub status: Status,
    pub root: PathBuf,
    pub created_ms: u64,
    pub actor: Option<Actor>,
    pub worktree: bool,
    /// Folders the task shares with the project.
    pub linked: Vec<String>,
    /// Folders that were to be linked, but that the project did not have, or the
    /// task has no place for or something else at.
    pub missing: Vec<String>,
    pub conflicts: Vec<Conflict>,
    pub can_undo: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Usage {
    /// Snapshots, journals and rescued files.
    pub store_bytes: u64,
    /// Task folders. Overstated where files share disk blocks.
    pub workspace_bytes: u64,
}

/// What a file must be for an edit to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Absent,
    /// The lowercase hex SHA-256 of its contents.
    Sha256(String),
}

#[derive(Debug, Clone)]
pub enum Content {
    /// `executable: None` keeps the bit of an existing file.
    Write { bytes: Vec<u8>, executable: Option<bool> },
    Delete,
}

/// One file of a direct edit; see [`Store::apply`].
#[derive(Debug, Clone)]
pub struct Edit {
    pub path: String,
    pub expected: Expected,
    pub content: Content,
}

struct Inner {
    options: StoreOptions,
    git_exe: PathBuf,
    root: PathBuf,
    folder: PathBuf,
    changesets: PathBuf,
    workspaces: PathBuf,
    lander: Lander,
    git: Git,
    recovered: Mutex<Vec<Recovery>>,
    telemetry: Option<Telemetry>,
}

/// The changesets of one project. Cheap to clone. Several processes may open
/// the same store; their operations take turns.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

/// One task's isolated copy of the project, and the changes made in it.
#[derive(Clone)]
pub struct Changeset {
    inner: Arc<Inner>,
    id: String,
    root: PathBuf,
}

/// Held while the store or a project is changed. The file has a byte in it in
/// the meantime, so that the next one can tell if a holder died.
struct Guard(File);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.set_len(0);
    }
}

fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).context(|| format!("create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .context(|| format!("restrict {}", path.display()))?;
    }
    Ok(())
}

fn folder_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}

fn retry<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    let mut tries = 1;
    loop {
        match attempt() {
            Err(Error::Busy) if tries < TRIES => {
                std::thread::sleep(Duration::from_millis(50 << tries));
                tries += 1;
            }
            other => return other,
        }
    }
}

/// Whether the task has the folder around `path`. If not, all of it is left out
/// of the task, as build output is, and a link there would be in the way.
fn place(task: &Root, path: &str) -> Result<bool> {
    let Some(folder) = path::parent(path) else { return Ok(true) };
    Ok(task.state_shallow(folder).context(|| format!("read {folder}"))?.is_some_and(|meta| meta.is_dir()))
}

fn check_links(links: &[String]) -> Result<()> {
    for (index, link) in links.iter().enumerate() {
        path::check(link)?;
        if let Some(other) = links[..index].iter().find(|other| path::within(other, link) || path::within(link, other)) {
            return Err(Error::InvalidOptions(format!("link lists {link:?} and {other:?}, and one holds the other")));
        }
    }
    Ok(())
}

/// The store of the project at `root`, in the data folder.
pub(crate) fn store_folder(data: &Path, root: &Path) -> PathBuf {
    data.join("projects").join(project_key(root))
}

fn project_key(root: &Path) -> String {
    let mut path = root.as_os_str().as_encoded_bytes();
    fsx::hash(&mut path).expect("reading memory does not fail")[..32].to_string()
}

/// False if the store is new.
pub(crate) fn check_format(folder: &Path) -> Result<bool> {
    match std::fs::read_to_string(folder.join("format")) {
        Ok(text) if text == FORMAT => Ok(true),
        Ok(text) => Err(Error::Store {
            path: folder.to_path_buf(),
            reason: format!("its format {:?} is not known to this version", text.trim()),
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context(|| "read the store's format".into()),
    }
}

fn reference(id: &str, name: &str) -> String {
    format!("refs/cs/{id}/{name}")
}

/// The short ref name git writes in conflict markers.
fn label(id: &str, side: &str) -> String {
    format!("cs/{id}/{side}")
}

impl Store {
    /// Opens the store of a project, creating it if needed, and completes or
    /// takes back anything an earlier crash interrupted.
    pub fn open(options: StoreOptions) -> Result<Store> {
        check_links(&options.link)?;
        let telemetry = options.telemetry.as_ref().map(Telemetry::start).transpose()?;
        let git_exe = options.git.clone().unwrap_or_else(|| PathBuf::from("git"));
        git::check_version(&git_exe)?;
        let root = fsx::canonical(&options.project_root)
            .context(|| format!("open {}", options.project_root.display()))?;
        if !root.is_dir() {
            return Err(Error::Unsupported(format!("{} is not a folder", root.display())));
        }
        private_dir(&options.data_dir)?;
        let data = fsx::canonical(&options.data_dir).context(|| "open the data folder".into())?;
        let workspaces = match &options.workspace_dir {
            Some(path) => {
                std::fs::create_dir_all(path).context(|| format!("create {}", path.display()))?;
                fsx::canonical(path).context(|| "open the workspace folder".into())?
            }
            None => data.join("workspaces"),
        };
        let folder = store_folder(&data, &root);
        let workspaces = workspaces.join(project_key(&root));
        for (path, what) in [(&folder, "data"), (&workspaces, "workspace")] {
            if path.starts_with(&root) || root.starts_with(path) {
                return Err(Error::Store {
                    path: path.clone(),
                    reason: format!("the {what} folder and the project must be outside each other"),
                });
            }
        }
        let changesets = folder.join("changesets");
        let lander = Lander { journals: folder.join("journal"), rescued: folder.join("rescued"), log: Log::new(history::folder(&folder)) };
        for path in [&folder, &changesets, &folder.join(LOCKS), &history::folder(&folder), &lander.journals, &lander.rescued, &workspaces] {
            private_dir(path)?;
        }
        let (guard, _) = Guard::take(&folder)?;
        if !check_format(&folder)? {
            let what = || "create the store".to_string();
            let above = |path: &Path| path.parent().map_or(path.to_path_buf(), Path::to_path_buf);
            fsx::flush_tree(&workspaces, &above(&workspaces)).context(what)?;
            fsx::flush_tree(&folder, &above(&data)).context(what)?;
            std::fs::write(folder.join("project"), root.as_os_str().as_encoded_bytes())
                .and_then(|()| fsx::write_durable(&folder.join("format"), FORMAT.as_bytes()))
                .context(|| "create the store".into())?;
        }
        lander.log.create()?;
        let git = Git::open(&git_exe, &folder.join(history::OBJECTS))?;
        // After a power cut there may be no other sign of an interruption.
        git.clear_locks()?;
        let store = Store {
            inner: Arc::new(Inner {
                options, git_exe, root, folder, changesets, workspaces, lander, git,
                recovered: Mutex::new(Vec::new()),
                telemetry,
            }),
        };
        store.inner.recover()?;
        for state in store.inner.states()? {
            if matches!(state.status, Status::Creating | Status::Removing) {
                store.inner.remove(state)?;
            }
        }
        // Daily, as it can take a while. A failure only delays it.
        if store.inner.lander.log.cleanup_due()
            && history::expire(&store.inner.git, store.inner.options.history).unwrap_or(false)
        {
            let _ = store.inner.git.collect_garbage();
        }
        drop(guard);
        Ok(store)
    }

    pub fn project_root(&self) -> &Path {
        &self.inner.root
    }

    /// Interrupted operations this handle has completed or taken back.
    pub fn recovered(&self) -> Vec<Recovery> {
        self.inner.recovered.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Copies the project, as it is now, to a new task folder.
    pub fn begin(&self, id: &str) -> Result<Changeset> {
        self.inner.observe("begin", Some(id), |_| self.inner.begin(id, None))
    }

    /// Like [`Store::begin`]; the history will name `actor` for what lands.
    pub fn begin_as(&self, id: &str, actor: Actor) -> Result<Changeset> {
        actor.check()?;
        self.inner.observe("begin", Some(id), |note| {
            note.agent(Some(&actor));
            self.inner.begin(id, Some(actor))
        })
    }

    /// Who changed which project files, and when; newest first.
    pub fn history(&self, query: &HistoryQuery) -> Result<Vec<Record>> {
        history::query(&self.inner.lander.log, query)
    }

    /// What a record of the history changed in one file, as a patch.
    pub fn history_diff(&self, record: &str, path: &str) -> Result<String> {
        history::diff(&self.inner.lander.log, &self.inner.git, record, path)
    }

    pub fn get(&self, id: &str) -> Result<Changeset> {
        state::check_id(id)?;
        let state = state::load(&self.inner.changesets, id)?;
        if matches!(state.status, Status::Creating | Status::Removing) {
            return Err(Error::NotFound(id.to_string()));
        }
        Ok(self.inner.handle(&state))
    }

    /// All changesets, oldest first.
    pub fn list(&self) -> Result<Vec<ChangesetInfo>> {
        let mut states = self.inner.states()?;
        states.retain(|state| !matches!(state.status, Status::Creating | Status::Removing));
        states.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
        Ok(states.into_iter().map(info).collect())
    }

    /// Edits project files directly, all or none, taking turns with landings.
    /// For applications whose tasks work in the project folder itself.
    pub fn apply(&self, edits: &[Edit]) -> Result<Landing> {
        self.apply_edits(edits, None)
    }

    /// Like [`Store::apply`]; the history will name `actor`.
    pub fn apply_as(&self, edits: &[Edit], actor: &Actor) -> Result<Landing> {
        actor.check()?;
        self.apply_edits(edits, Some(actor))
    }

    fn apply_edits(&self, edits: &[Edit], actor: Option<&Actor>) -> Result<Landing> {
        self.inner.observe("edit", None, |note| {
            note.agent(actor);
            let landing = self.inner.edit(edits, actor)?;
            note.landing(&landing);
            Ok(landing)
        })
    }
    pub fn usage(&self) -> Result<Usage> {
        Ok(Usage {
            store_bytes: folder_size(&self.inner.folder),
            workspace_bytes: folder_size(&self.inner.workspaces),
        })
    }

    /// Deletes snapshots no changeset needs any more. Can take a while.
    pub fn collect_garbage(&self) -> Result<()> {
        let _guard = self.inner.lock()?;
        let states = self.inner.states()?;
        let live: BTreeSet<&str> = states.iter().flat_map(ChangesetState::commits).collect();
        let stale: Vec<String> = self
            .inner
            .git
            .refs("refs/cs/")?
            .into_iter()
            .filter(|(_, oid)| !live.contains(oid.as_str()))
            .map(|(name, _)| name)
            .collect();
        self.inner.git.delete_refs(&stale)?;
        history::expire(&self.inner.git, self.inner.options.history)?;
        self.inner.git.collect_garbage()
    }

    /// Deletes the store and all task folders. Unless `force` is set, refuses
    /// if a changeset holds work that is not in the project.
    /// Other handles on this store must not be used afterwards.
    pub fn destroy(self, force: bool) -> Result<()> {
        // In order, so that two of these cannot wait for each other.
        let tasks = (0..TASK_LOCKS).map(|number| self.inner.lock_file(number)).collect::<Result<Vec<_>>>()?;
        let guard = self.inner.lock()?;
        if !force {
            let mut unlanded = Vec::new();
            for state in self.inner.states()? {
                if matches!(state.status, Status::Creating | Status::Removing) {
                    continue;
                }
                let state = match self.inner.capture(state.clone()) {
                    Ok((state, _)) => state,
                    // Its folder is gone; the last capture may still matter.
                    Err(Error::Io { source, .. }) if source.kind() == ErrorKind::NotFound => state,
                    Err(e) => return Err(e),
                };
                if !self.inner.git.same_tree(&state.base, &state.task)? {
                    unlanded.push(state.id);
                }
            }
            if !unlanded.is_empty() {
                return Err(Error::UnlandedWork(unlanded));
            }
        }
        for state in self.inner.states()? {
            self.inner.remove(state)?;
        }
        // Windows does not delete an open file.
        drop((guard, tasks));
        for path in [&self.inner.workspaces, &self.inner.folder] {
            fsx::remove_tree(path).context(|| format!("delete {}", path.display()))?;
        }
        Ok(())
    }
}

fn info(state: ChangesetState) -> ChangesetInfo {
    ChangesetInfo {
        can_undo: can_undo(&state),
        id: state.id,
        status: state.status,
        root: state.root,
        created_ms: state.created_ms,
        actor: state.actor,
        worktree: state.worktree,
        linked: state.linked,
        missing: state.missing,
        conflicts: state.conflicts,
    }
}

fn can_undo(state: &ChangesetState) -> bool {
    state.landed.as_ref().is_some_and(|landed| landed.after == state.base)
}

impl Guard {
    /// Also says whether the last holder died before it was done.
    fn take(folder: &Path) -> Result<(Guard, bool)> {
        let what = || "lock the store".to_string();
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join("lock"))
            .context(what)?;
        file.lock().context(what)?;
        let died = file.metadata().context(what)?.len() > 0;
        file.set_len(1).context(what)?;
        Ok((Guard(file), died))
    }
}

impl Inner {
    /// Held while a task's folder is used. Always taken before the store's own
    /// lock, so that long work on one task need not hold up the others.
    fn lock_task(&self, id: &str) -> Result<File> {
        // Some disks take `T` and `t` for the same task.
        let hash = fsx::hash(&mut id.to_ascii_lowercase().as_bytes()).context(|| "lock the task".into())?;
        self.lock_file(u8::from_str_radix(&hash[..2], 16).unwrap_or(0) % TASK_LOCKS)
    }

    fn lock_file(&self, number: u8) -> Result<File> {
        let what = || "lock the task".to_string();
        let path = self.folder.join(LOCKS).join(number.to_string());
        let file = File::options().read(true).write(true).create(true).truncate(false).open(path).context(what)?;
        file.lock().context(what)?;
        Ok(file)
    }

    fn lock(&self) -> Result<Guard> {
        let (guard, died) = Guard::take(&self.folder)?;
        if died {
            self.git.clear_locks()?;
        }
        self.recover()?;
        Ok(guard)
    }

    fn save(&self, state: &ChangesetState) -> Result<()> {
        // It names commits, which must not be missing when it is read again.
        self.git.flush()?;
        state::save(&self.changesets, state)
    }

    fn recover(&self) -> Result<()> {
        for path in self.lander.pending()? {
            let recovery = self.lander.recover(&path, &|state| self.save(state))?;
            self.observe("recover", recovery.changeset.as_deref(), |note| {
                note.outcome(match recovery.direction {
                    Direction::Finished => "finished",
                    Direction::TakenBack => "taken_back",
                });
                Ok(())
            })?;
            self.recovered.lock().unwrap_or_else(|e| e.into_inner()).push(recovery);
        }
        Ok(())
    }

    fn project(&self) -> Result<Root> {
        Root::open(&self.root).context(|| format!("open {}", self.root.display()))
    }

    fn states(&self) -> Result<Vec<ChangesetState>> {
        let what = || "list changesets".to_string();
        let mut states = Vec::new();
        for entry in std::fs::read_dir(&self.changesets).context(what)? {
            let name = entry.context(what)?.file_name().to_string_lossy().into_owned();
            match state::load(&self.changesets, &name) {
                Ok(state) => states.push(state),
                // `begin` was stopped before it did anything else.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(states)
    }

    /// Reports an operation, if the options ask for it.
    fn observe<T>(&self, name: &'static str, changeset: Option<&str>, work: impl FnOnce(&mut Note) -> Result<T>) -> Result<T> {
        let mut note = Note::start(name, changeset);
        let result = work(&mut note);
        if let Some(telemetry) = &self.telemetry {
            telemetry.send(note.end(result.as_ref().err()));
        }
        result
    }

    fn edit(&self, edits: &[Edit], actor: Option<&Actor>) -> Result<Landing> {
        let _guard = self.lock()?;
        let root = self.project()?;
        let mut plans = Vec::with_capacity(edits.len());
        let mut changes = Vec::with_capacity(edits.len());
        let mut changed = Changed::default();
        let mut seen = BTreeSet::new();
        for edit in edits {
            path::check(&edit.path)?;
            if !seen.insert(&edit.path) {
                return Err(Error::InvalidPath { path: edit.path.clone(), reason: "it is listed twice" });
            }
            let now = root.state(&edit.path).context(|| format!("read {}", edit.path))?;
            let executable = match (&edit.expected, &now) {
                (Expected::Absent, FileState::Absent) => false,
                (Expected::Sha256(wanted), FileState::File { sha256, executable }) if wanted == sha256 => *executable,
                _ => {
                    changed.paths.push(edit.path.clone());
                    continue;
                }
            };
            let (after, kind) = match &edit.content {
                Content::Delete if now == FileState::Absent => continue,
                Content::Delete => (New::Absent, ChangeKind::Deleted),
                Content::Write { bytes, executable: wanted } => {
                    let wanted = wanted.unwrap_or(executable);
                    let after = FileState::File {
                        sha256: fsx::hash(&mut bytes.as_slice()).expect("reading memory does not fail"),
                        executable: wanted,
                    };
                    if after.same(&now) {
                        continue;
                    }
                    let kind = if now == FileState::Absent { ChangeKind::Added } else { ChangeKind::Modified };
                    (New::Bytes { bytes: bytes.clone(), executable: wanted }, kind)
                }
            };
            changes.push(Change { path: edit.path.clone(), kind, sensitive: path::sensitive(&edit.path, None) });
            plans.push(Plan { path: edit.path.clone(), before: now, after });
        }
        if !changed.paths.is_empty() {
            return Ok(Landing::ProjectChanged(changed));
        }
        if plans.is_empty() {
            return Ok(Landing::Landed(Landed { changes, rescued: Vec::new() }));
        }
        let record = self.record_edit(&root, &plans, actor)?;
        self.git.flush()?;
        let id = record.id.clone();
        let result = self.lander.apply(&root, plans, None, None, Some(record), &|_| Ok(()));
        self.settle(&id, &result);
        Ok(match result? {
            Applied::Done { rescued } => Landing::Landed(Landed { changes, rescued }),
            Applied::Changed(changed) => Landing::ProjectChanged(changed),
        })
    }

    /// Stores both versions of the files an edit will change.
    fn record_edit(&self, root: &Root, plans: &[Plan], actor: Option<&Actor>) -> Result<Record> {
        let repo = self.user_repo()?;
        let rules = self.rules(repo.as_ref())?;
        let include = scan::compile_include(&self.include_lines(root))?;
        let tracked = repo.as_ref().map(UserRepo::tracked).transpose()?.unwrap_or_default();
        let withheld: BTreeSet<&str> = plans
            .iter()
            .map(|plan| plan.path.as_str())
            .filter(|path| scan::left_out(root, &rules, &include, &tracked, path, false))
            .collect();
        let kept = || plans.iter().filter(|plan| !withheld.contains(plan.path.as_str()));
        let mut modes = BTreeMap::new();
        let mut old = Vec::new();
        for plan in kept() {
            if let FileState::File { executable, .. } = plan.before {
                modes.insert(plan.path.clone(), executable);
                old.push(Entry { path: plan.path.clone(), link: false });
            }
        }
        let new: Vec<(&str, bool, &[u8])> = kept()
            .filter_map(|plan| match &plan.after {
                New::Bytes { bytes, executable } => Some((plan.path.as_str(), *executable, bytes.as_slice())),
                _ => None,
            })
            .collect();
        let names = ["refs/edit/before", "refs/edit/after"];
        let before = retry(|| self.git.snapshot(root, &old, names[0], None, &modes))?;
        let after = self.git.import(&new, names[1])?;
        let (mut befores, mut afters) = (self.git.versions(&before)?, self.git.versions(&after)?);
        let mut changes = plans
            .iter()
            .map(|plan| {
                let mut change =
                    FileChange::new(plan.path.clone(), befores.remove(&plan.path), afters.remove(&plan.path));
                if withheld.contains(plan.path.as_str()) {
                    change.withheld = true;
                    change.kind = match (&plan.before, &plan.after) {
                        (FileState::Absent, _) => ChangeKind::Added,
                        (_, New::Absent) => ChangeKind::Deleted,
                        _ => ChangeKind::Modified,
                    };
                }
                change
            })
            .collect::<Vec<_>>();
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let record = Record::new(Action::Edited, None, actor, changes);
        history::pin(&self.git, self.options.history, &record.id, &before, &after)?;
        self.git.delete_refs(&names.map(String::from))?;
        Ok(record)
    }

    /// Lets go of what a record would have named, if nothing came of it.
    fn settle(&self, id: &str, result: &Result<Applied>) {
        if !matches!(result, Ok(Applied::Done { .. }) | Err(Error::Stopped)) {
            // If this fails, they expire like the others.
            let _ = history::unpin(&self.git, id);
        }
    }

    /// Notes what changed in the project since it was last read, other than by
    /// this library. `now` is a snapshot of it.
    fn notice(&self, root: &Root, now: &str) -> Result<()> {
        let log = &self.lander.log;
        if let Some(seen) = log.seen()?.filter(|seen| self.git.has(&seen.commit)) {
            // What our own operations made of each file since then.
            let mut ours: BTreeMap<String, Option<Blob>> = BTreeMap::new();
            for change in log.read(seen.log_length)?.into_iter().flat_map(|record| record.changes) {
                if !change.withheld {
                    ours.insert(change.path, change.after);
                }
            }
            let mut pairs = Vec::new();
            for difference in self.git.differences(&seen.commit, now)? {
                let expected = ours.remove(&difference.path).unwrap_or(difference.before);
                pairs.push((difference.path, expected, difference.after));
            }
            if !ours.is_empty() {
                let mut versions = self.git.versions(now)?;
                pairs.extend(ours.into_iter().map(|(path, expected)| {
                    let found = versions.remove(&path);
                    (path, expected, found)
                }));
            }
            pairs.retain(|(_, expected, found)| !same_version(expected.as_ref(), found.as_ref()));
            // A change of rules can hide a file that is still there, or show
            // one that was there before.
            let mut last: Option<BTreeMap<String, Option<Blob>>> = None;
            let mut changes = Vec::new();
            for (path, expected, found) in pairs {
                if found.is_none() && root.state(&path).context(|| format!("read {path}"))? != FileState::Absent {
                    continue;
                }
                if expected.is_none() {
                    if last.is_none() {
                        let all = log.read(0)?.into_iter().flat_map(|record| record.changes);
                        last = Some(all.map(|change| (change.path, change.after)).collect());
                    }
                    let known = last.as_ref().and_then(|last| last.get(&path)).cloned().flatten();
                    if known.is_some() && same_version(known.as_ref(), found.as_ref()) {
                        continue;
                    }
                }
                changes.push(FileChange::new(path, expected, found));
            }
            if !changes.is_empty() {
                changes.sort_by(|a, b| a.path.cmp(&b.path));
                let mut record = Record::new(Action::Outside, None, None, changes);
                record.since_ms = Some(seen.time_ms);
                history::pin(&self.git, self.options.history, &record.id, &seen.commit, now)?;
                log.append(&record)?;
            }
        }
        self.git.set_ref("refs/seen/project", now)?;
        log.set_seen(&Seen { commit: now.to_string(), time_ms: history::now_ms(), log_length: log.length()? })
    }

    fn handle(self: &Arc<Self>, state: &ChangesetState) -> Changeset {
        Changeset { inner: self.clone(), id: state.id.clone(), root: state.root.clone() }
    }

    fn keep(&self, id: &str, commit: &str) -> Result<()> {
        self.git.set_ref(&reference(id, &format!("keep/{commit}")), commit)
    }

    /// The project's own repository, if tasks may use it.
    fn user_repo(&self) -> Result<Option<UserRepo>> {
        UserRepo::find(&self.git_exe, &self.root)
    }

    fn rules(&self, repo: Option<&UserRepo>) -> Result<Rules> {
        let outside = repo.map(UserRepo::outside_ignores).transpose()?.unwrap_or_default();
        Rules::new(&self.options.exclude, &outside, self.options.default_excludes, self.options.limits)
    }

    fn include_lines(&self, root: &Root) -> Vec<String> {
        let mut lines = self.options.include.clone();
        if let Ok(file) = root.open_file(INCLUDE_FILE) {
            lines.extend(BufReader::new(file).lines().map_while(std::io::Result::ok));
        }
        lines
    }

    fn begin(self: &Arc<Self>, id: &str, actor: Option<Actor>) -> Result<Changeset> {
        state::check_id(id)?;
        let _guard = self.lock()?;
        let folder = self.changesets.join(id);
        if state::path(&self.changesets, id).exists() {
            return Err(Error::Exists(id.to_string()));
        }
        std::fs::create_dir_all(&folder)
            .and_then(|()| fsx::flush_tree(&folder, &self.changesets))
            .context(|| format!("create {}", folder.display()))?;
        let project = self.project()?;
        let repo = self.user_repo()?;
        let mut state = ChangesetState {
            version: STATE_VERSION,
            id: id.to_string(),
            status: Status::Creating,
            created_ms: history::now_ms(),
            actor,
            root: self.workspaces.join(id),
            worktree: match &repo {
                Some(repo) => self.options.worktrees && repo.has_commit()?,
                None => false,
            },
            include: self.include_lines(&project),
            linked: Vec::new(),
            missing: Vec::new(),
            base: String::new(),
            task: String::new(),
            merged: None,
            landed: None,
            conflicts: Vec::new(),
        };
        self.save(&state)?;
        match self.fill(&project, repo.as_ref(), &mut state) {
            Ok(()) => Ok(self.handle(&state)),
            Err(Error::Stopped) => Err(Error::Stopped),
            Err(error) => {
                // Opening the store tries again if this fails.
                let _ = self.remove(state);
                Err(error)
            }
        }
    }

    fn fill(&self, project: &Root, repo: Option<&UserRepo>, state: &mut ChangesetState) -> Result<()> {
        let include = scan::compile_include(&state.include)?;
        let rules = self.rules(repo)?;
        let tracked = repo.map(UserRepo::tracked).transpose()?.unwrap_or_default();
        state.linked = self.choose_links(project, &rules, &include, &tracked, &self.options.link, state)?;
        let files = scan::scan(project, &rules, &include, &tracked, &state.linked)?.files;
        let included = scan::included(project, &include, &files, &state.linked)?;
        if let (true, Some(repo)) = (state.worktree, repo) {
            repo.add_worktree(&state.root)?;
        } else {
            std::fs::create_dir(&state.root).context(|| format!("create {}", state.root.display()))?;
        }
        failpoint::hit()?;
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        let copying = |path: &str| format!("copy {path} to the task folder");
        let copy = |paths: &[&str], read_ahead| {
            fsx::copy_all(project, paths, &task, read_ahead)
                .map_err(|(path, source)| Error::Io { context: copying(&path), source })
        };
        let paths: Vec<&str> = files.iter().map(|entry| entry.path.as_str()).collect();
        let kinds = copy(&paths, true)?;
        // The base is the copy itself, so the two cannot disagree. Files deleted
        // since they were listed are simply not there.
        let copied: Vec<Entry> = files
            .into_iter()
            .zip(kinds)
            .filter(|(_, kind)| *kind != Copied::Nothing)
            .map(|(entry, kind)| Entry { path: entry.path, link: kind == Copied::Link })
            .collect();
        let import = reference(&state.id, "import");
        let base = retry(|| self.git.snapshot(&task, &copied, &import, None, &tracked))?;
        self.keep(&state.id, &base)?;
        self.notice(project, &base)?;
        copy(&included.iter().map(String::as_str).collect::<Vec<_>>(), false)?;
        // Last, so that nothing above can write through one.
        let mut linked = Vec::new();
        for path in std::mem::take(&mut state.linked) {
            if place(&task, &path)? { linked.push(path) } else { state.missing.push(path) }
        }
        state.linked = linked;
        if !state.linked.is_empty() {
            state.version = LINKED_VERSION;
        }
        for path in &state.linked {
            links::link(project, &task, &task, path, &state.linked)?;
        }
        // Files a power cut emptied would look like changes made by the task.
        let parent = self.workspaces.parent().unwrap_or(&self.workspaces);
        fsx::flush_tree(&state.root, parent).context(|| "flush the task folder".into())?;
        state.base = base.clone();
        state.task = base;
        state.status = Status::Open;
        self.save(state)
    }

    /// Decides which of `folders` to link. Refuses those that hold project files:
    /// the task's changes to them would silently be lost.
    fn choose_links(
        &self,
        project: &Root,
        rules: &Rules,
        include: &Gitignore,
        tracked: &BTreeMap<String, bool>,
        folders: &[String],
        state: &mut ChangesetState,
    ) -> Result<Vec<String>> {
        let mut listings = BTreeMap::new();
        let mut chosen = Vec::new();
        for path in folders {
            let refuse = |reason| Err(Error::CannotLink { path: path.clone(), reason });
            let meta = project.state_shallow(path).context(|| format!("read {path}"))?;
            // Under another spelling, rules and snapshots would not know it.
            let Some(meta) = meta.filter(|_| scan::listed(project, path, &mut listings)) else {
                if !state.missing.contains(path) {
                    state.missing.push(path.clone());
                }
                continue;
            };
            if !meta.is_dir() {
                return refuse("it is not a folder");
            }
            if tracked.keys().any(|file| path::within(path, file)) {
                return refuse("git tracks files in it, or the task's changes include some");
            }
            if !scan::left_out(project, rules, include, tracked, path, true) {
                return refuse("it is not ignored, so it holds project files");
            }
            chosen.push(path.clone());
        }
        Ok(chosen)
    }

    fn link(&self, mut state: ChangesetState, folders: &[String]) -> Result<()> {
        let mut all = state.linked.clone();
        let mut wanted: Vec<String> = Vec::new();
        for folder in folders.iter().filter(|folder| !state.linked.contains(folder)) {
            if !wanted.contains(folder) {
                wanted.push(folder.clone());
                all.push(folder.clone());
            }
        }
        check_links(&all)?;
        let (project, task) = (self.project()?, Root::open(&state.root).context(|| "open the task folder".into())?);
        private::settle(&task)?;
        let repo = self.user_repo()?;
        let mut known = repo.as_ref().map(UserRepo::tracked).transpose()?.unwrap_or_default();
        for commit in state.commits() {
            known.extend(self.git.paths(commit)?);
        }
        let include = scan::compile_include(&state.include)?;
        let chosen = self.choose_links(&project, &self.rules(repo.as_ref())?, &include, &known, &wanted, &mut state)?;
        let mut linked = state.linked.clone();
        // What the task made there itself is its own, and stays.
        for path in chosen {
            if place(&task, &path)? && task.state_shallow(&path).context(|| format!("read {path}"))?.is_none() {
                linked.push(path);
            } else if !state.missing.contains(&path) {
                state.missing.push(path);
            }
        }
        state.missing.retain(|path| !linked.contains(path));
        state.linked = linked;
        if !state.linked.is_empty() {
            state.version = LINKED_VERSION;
        }
        // First, so that no link is ever taken for a change of the task.
        self.save(&state)?;
        let mut absent = Vec::new();
        for path in folders.iter().filter(|path| state.linked.contains(path)) {
            let what = || format!("read {path}");
            let there = task.state_shallow(path).context(what)?.is_some();
            let source = project.state_shallow(path).context(what)?.is_some_and(|meta| meta.is_dir());
            if !there && source && place(&task, path)? && !absent.contains(path) {
                absent.push(path.clone());
            }
        }
        let result = private::link(&project, &task, &absent, &state.linked);
        if !matches!(result, Ok(()) | Err(Error::Stopped)) {
            let _ = private::settle(&task);
        }
        result
    }

    fn make_private(&self, state: &ChangesetState, folders: &[String]) -> Result<()> {
        let mut chosen: Vec<&String> = Vec::new();
        for folder in folders {
            if !state.linked.contains(folder) {
                return Err(Error::InvalidPath { path: folder.clone(), reason: "it was not linked when the task began" });
            }
            if !chosen.contains(&folder) {
                chosen.push(folder);
            }
        }
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        private::settle(&task)?;
        let result = private::make(&self.project()?, &task, &chosen, &state.linked);
        if !matches!(result, Ok(()) | Err(Error::Stopped)) {
            // Frees the space; the next operation tries again.
            let _ = private::settle(&task);
        }
        result
    }

    fn remove(&self, mut state: ChangesetState) -> Result<()> {
        state.status = Status::Removing;
        self.save(&state)?;
        fsx::remove_tree(&state.root).context(|| format!("delete {}", state.root.display()))?;
        failpoint::hit()?;
        if state.worktree {
            if let Some(repo) = self.user_repo()? {
                // Fails if it was never registered, or already removed.
                let _ = repo.remove_worktree(&state.root);
            }
        }
        let names: Vec<String> =
            self.git.refs(&reference(&state.id, ""))?.into_iter().map(|(name, _)| name).collect();
        failpoint::hit()?;
        self.git.delete_refs(&names)?;
        failpoint::hit()?;
        let folder = self.changesets.join(&state.id);
        fsx::remove_tree(&folder).context(|| format!("delete {}", folder.display()))
    }

    /// Records the task folder. The state is saved if anything changed.
    fn capture(&self, mut state: ChangesetState) -> Result<(ChangesetState, Vec<Skipped>)> {
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        private::settle(&task)?;
        let mut known = self.git.paths(&state.base)?;
        if state.task != state.base {
            known.extend(self.git.paths(&state.task)?);
        }
        let (commit, skipped) = self.record(&task, &state, self.user_repo()?.as_ref(), known)?;
        if !self.git.same_tree(&commit, &state.task)? {
            state.task = commit;
            state.merged = None;
            if state.status != Status::Conflicted {
                state.status = Status::Captured;
            }
            self.save(&state)?;
        }
        Ok((state, skipped))
    }

    /// Records the project as it is now, as a successor of the task's base.
    fn capture_project(&self, state: &ChangesetState) -> Result<String> {
        let repo = self.user_repo()?;
        let mut known = self.git.paths(&state.base)?;
        if let Some(repo) = &repo {
            known.extend(repo.tracked()?);
        }
        let project = self.project()?;
        let now = self.record(&project, state, repo.as_ref(), known)?.0;
        self.notice(&project, &now)?;
        Ok(now)
    }

    fn record(
        &self,
        root: &Root,
        state: &ChangesetState,
        repo: Option<&UserRepo>,
        known: BTreeMap<String, bool>,
    ) -> Result<(String, Vec<Skipped>)> {
        let rules = self.rules(repo)?;
        let include = scan::compile_include(&state.include)?;
        let (commit, skipped) = retry(|| {
            let Scan { files, skipped } = scan::scan(root, &rules, &include, &known, &state.linked)?;
            let import = reference(&state.id, "import");
            Ok((self.git.snapshot(root, &files, &import, Some(&state.base), &known)?, skipped))
        })?;
        self.keep(&state.id, &commit)?;
        Ok((commit, skipped))
    }

    fn changes(&self, from: &str, to: &str) -> Result<Vec<Change>> {
        let mut blobs = self.git.blobs()?;
        self.git
            .differences(from, to)?
            .into_iter()
            .map(|difference| {
                let target = match &difference.after {
                    Some(Blob { kind: BlobKind::Link, oid }) => Some(blobs.text(oid)?),
                    _ => None,
                };
                Ok(Change {
                    sensitive: path::sensitive(&difference.path, target.as_deref()),
                    kind: match (&difference.before, &difference.after) {
                        (None, _) => ChangeKind::Added,
                        (_, None) => ChangeKind::Deleted,
                        _ => ChangeKind::Modified,
                    },
                    path: difference.path,
                })
            })
            .collect()
    }

    /// Turns the files of `root` from one commit into another.
    fn switch(&self, root: &Root, from: &str, to: &str, next: ChangesetState, story: Option<(Action, Option<&Actor>)>) -> Result<Applied> {
        let mut blobs = self.git.blobs()?;
        let differences = self.git.differences(from, to)?;
        let record = story.filter(|_| !differences.is_empty()).map(|(action, actor)| {
            let changes = differences.iter().cloned().map(|d| FileChange::new(d.path, d.before, d.after)).collect();
            Record::new(action, Some(&next.id), actor, changes)
        });
        if let Some(record) = &record {
            history::pin(&self.git, self.options.history, &record.id, from, to)?;
        }
        self.git.flush()?;
        let id = record.as_ref().map(|record| record.id.clone());
        let plans = differences
            .into_iter()
            .map(|difference| {
                Ok(Plan {
                    before: blob_state(difference.before.as_ref(), &mut blobs)?,
                    after: difference.after.map_or(New::Absent, New::Blob),
                    path: difference.path,
                })
            })
            .collect::<Result<Vec<Plan>>>()?;
        let result = self.lander.apply(root, plans, Some(&mut blobs), Some(next), record, &|state| self.save(state));
        if let Some(id) = id {
            self.settle(&id, &result);
        }
        result
    }

    fn switch_task(&self, state: &ChangesetState, to: &str, next: ChangesetState) -> Result<()> {
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        match self.switch(&task, &state.task, to, next, None)? {
            Applied::Done { .. } => Ok(()),
            Applied::Changed(changed) => Err(Error::TaskFolderChanged(changed.paths)),
        }
    }

    fn merge(&self, state: ChangesetState) -> Result<Merge> {
        if state.status == Status::Conflicted {
            return Err(Error::Unresolved(state.conflicts.into_iter().map(|conflict| conflict.path).collect()));
        }
        let (state, _) = self.capture(state)?;
        let id = state.id.clone();
        let project = self.capture_project(&state)?;
        // Refs rather than commits, so conflict markers have readable names.
        self.git.set_refs(&[
            (&reference(&id, "project"), &project),
            (&reference(&id, "task"), &state.task),
        ])?;
        let (tree, conflicts) = self.git.merge(&label(&id, "project"), &label(&id, "task"))?;
        let merged = self.git.commit_tree(&tree, &project)?;
        self.keep(&id, &merged)?;
        let mut next = state.clone();
        next.base = project.clone();
        next.task = merged.clone();
        next.landed = None;
        if conflicts.is_empty() {
            next.status = Status::Merged;
            next.merged = Some(merged.clone());
            self.switch_task(&state, &merged, next)?;
            let changes = self.changes(&project, &merged)?;
            return Ok(Merge::Clean(Merged { changeset: id, commit: merged, changes }));
        }
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        clear_conflicts(&task)?;
        let mut blobs = self.git.blobs()?;
        let result = self.git.differences(&project, &merged)?;
        for (index, file) in conflicts.into_iter().enumerate() {
            let mut save = |blob: &Option<Blob>, side: &str| -> Result<Option<String>> {
                let Some(blob) = blob else { return Ok(None) };
                let path = format!("{STAGE_DIR}/{CONFLICTS}/{index}/{side}");
                let what = || format!("write {path}");
                let Some((dir, name)) = task.make_parent(&path).context(what)? else {
                    return Err(Error::TaskFolderChanged(vec![STAGE_DIR.into()]));
                };
                let mut copy = fsx::create_new(&dir, name).context(what)?;
                blobs.copy(&blob.oid, &mut copy)?;
                Ok(Some(path))
            };
            let (base, ours, theirs) =
                (save(&file.base, "base")?, save(&file.project, "project")?, save(&file.task, "task")?);
            let markers = match result.iter().find(|difference| difference.path == file.path) {
                Some(difference) => match &difference.after {
                    Some(blob) if blob.kind != BlobKind::Link => {
                        let mut bytes = Vec::new();
                        blobs.copy(&blob.oid, &mut bytes)?;
                        has_markers(&id, bytes.as_slice()).context(|| format!("read {}", file.path))?
                    }
                    _ => false,
                },
                None => false,
            };
            next.conflicts.push(Conflict {
                path: file.path,
                kinds: file.kinds.into_iter().collect(),
                markers,
                base,
                project: ours,
                task: theirs,
            });
        }
        next.status = Status::Conflicted;
        next.merged = None;
        let list = next.conflicts.clone();
        self.switch_task(&state, &merged, next)?;
        Ok(Merge::Conflicts(list))
    }

    fn land(&self, state: ChangesetState, merged: &Merged, options: &LandOptions) -> Result<Landing> {
        if state.status != Status::Merged || state.merged.as_deref() != Some(&merged.commit) {
            return Err(Error::StaleMerge);
        }
        // Not from `merged`, which the caller could have altered.
        let changes = self.changes(&state.base, &merged.commit)?;
        let approved: BTreeSet<&str> = options.approved.iter().map(String::as_str).collect();
        let waiting: Vec<Change> = changes
            .iter()
            .filter(|change| change.sensitive.is_some() && !approved.contains(change.path.as_str()))
            .cloned()
            .collect();
        if !waiting.is_empty() {
            return Ok(Landing::NeedsApproval(waiting));
        }
        if !options.allow_unrelated_changes {
            let now = self.capture_project(&state)?;
            let paths: Vec<String> =
                self.git.differences(&state.base, &now)?.into_iter().map(|difference| difference.path).collect();
            if !paths.is_empty() {
                return Ok(Landing::ProjectChanged(Changed { paths, ..Default::default() }));
            }
        }
        let mut next = state.clone();
        next.status = Status::Landed;
        next.landed = Some(LandedAt { before: state.base.clone(), after: merged.commit.clone() });
        next.base = merged.commit.clone();
        next.merged = None;
        Ok(match self.switch(&self.project()?, &state.base, &merged.commit, next, Some((Action::Landed, state.actor.as_ref())))? {
            Applied::Done { rescued } => Landing::Landed(Landed { changes, rescued }),
            Applied::Changed(changed) => Landing::ProjectChanged(changed),
        })
    }

    fn undo(&self, state: ChangesetState, actor: Option<&Actor>) -> Result<Undo> {
        let landed = match &state.landed {
            None => return Err(Error::CannotUndo("this changeset has not landed")),
            Some(_) if !can_undo(&state) => {
                return Err(Error::CannotUndo("it was merged with later project changes"))
            }
            Some(landed) => landed.clone(),
        };
        let changes = self.changes(&landed.after, &landed.before)?;
        let mut next = state.clone();
        next.base = landed.before.clone();
        next.landed = None;
        next.merged = None;
        if next.status != Status::Conflicted {
            next.status = Status::Captured;
        }
        Ok(match self.switch(&self.project()?, &landed.after, &landed.before, next, Some((Action::Undone, actor)))? {
            Applied::Done { rescued } => Undo::Undone(Landed { changes, rescued }),
            Applied::Changed(changed) => Undo::ProjectChanged(changed),
        })
    }

    fn resolve(&self, mut state: ChangesetState, paths: &[String]) -> Result<Vec<Conflict>> {
        let task = Root::open(&state.root).context(|| "open the task folder".into())?;
        let mut marked = Vec::new();
        for path in paths {
            if !state.conflicts.iter().any(|conflict| &conflict.path == path) {
                return Err(Error::InvalidPath { path: path.clone(), reason: "it has no open conflict" });
            }
            match task.open_file(path) {
                Ok(file) => {
                    if has_markers(&state.id, BufReader::new(file)).context(|| format!("read {path}"))? {
                        marked.push(path.clone());
                    }
                }
                // Deleting the file, or making it a link or folder, is a resolution
                // too. Systems disagree on the error for opening a folder.
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidInput) => {}
                Err(_) if matches!(task.state(path), Ok(FileState::Symlink { .. } | FileState::Directory)) => {}
                Err(e) => return Err(e).context(|| format!("read {path}")),
            }
        }
        if !marked.is_empty() {
            return Err(Error::Unresolved(marked));
        }
        state.conflicts.retain(|conflict| !paths.contains(&conflict.path));
        if state.conflicts.is_empty() {
            state.status = Status::Captured;
            clear_conflicts(&task)?;
        }
        self.save(&state)?;
        Ok(state.conflicts)
    }
}

fn same_version(a: Option<&Blob>, b: Option<&Blob>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let link = |blob: &Blob| blob.kind == BlobKind::Link;
            // Without execute bits on disk, their absence means nothing.
            a.oid == b.oid && if cfg!(unix) { a.kind == b.kind } else { link(a) == link(b) }
        }
        (None, None) => true,
        _ => false,
    }
}

fn clear_conflicts(task: &Root) -> Result<()> {
    let Ok(stage) = task.dir().open_dir_nofollow(STAGE_DIR) else { return Ok(()) };
    match stage.remove_dir_all(CONFLICTS) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e).context(|| "remove old conflict files".into()),
        _ => {}
    }
    drop(stage);
    let _ = task.dir().remove_dir(STAGE_DIR);
    Ok(())
}

fn has_markers(id: &str, mut file: impl BufRead) -> std::io::Result<bool> {
    let start = format!("<<<<<<< {}", label(id, "project"));
    let end = format!(">>>>>>> {}", label(id, "task"));
    let mut line = Vec::new();
    while file.read_until(b'\n', &mut line)? > 0 {
        if line.starts_with(start.as_bytes()) || line.starts_with(end.as_bytes()) {
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}

impl Changeset {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The task's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn info(&self) -> Result<ChangesetInfo> {
        self.load().map(info)
    }

    /// Runs an operation on the changeset's state, with the store locked.
    fn observe<T>(
        &self,
        name: &'static str,
        work: impl FnOnce(&mut Note, ChangesetState) -> Result<T>,
    ) -> Result<T> {
        self.inner.observe(name, Some(&self.id), |note| {
            let _task = self.inner.lock_task(&self.id)?;
            let _guard = self.inner.lock()?;
            let state = self.load()?;
            note.agent(state.actor.as_ref());
            work(note, state)
        })
    }

    fn load(&self) -> Result<ChangesetState> {
        let state = state::load(&self.inner.changesets, &self.id)?;
        if matches!(state.status, Status::Creating | Status::Removing) {
            return Err(Error::NotFound(self.id.clone()));
        }
        Ok(state)
    }

    /// Saves the task's changes, so they survive the loss of its folder.
    pub fn capture(&self) -> Result<Capture> {
        self.observe("capture", |note, state| {
            let (state, skipped) = self.inner.capture(state)?;
            let changes = self.inner.changes(&state.base, &state.task)?;
            note.files(changes.len());
            Ok(Capture { changes, skipped })
        })
    }

    /// Captures the task's changes and combines them with the project as it is
    /// now. The task folder then holds the result, for checks or for resolving
    /// conflicts. Stop the task's processes first.
    pub fn merge(&self) -> Result<Merge> {
        self.observe("merge", |note, state| {
            let merge = self.inner.merge(state)?;
            match &merge {
                Merge::Clean(merged) => {
                    note.outcome("clean");
                    note.files(merged.changes.len());
                }
                Merge::Conflicts(conflicts) => {
                    note.outcome("conflicts");
                    note.conflicts(conflicts.len());
                }
            }
            Ok(merge)
        })
    }

    /// Links more folders of the project, as [`StoreOptions::link`] does when a task
    /// begins; such as dependencies installed since. Does nothing where the task
    /// already has something. See [`ChangesetInfo`] for what is linked.
    pub fn link(&self, folders: &[String]) -> Result<()> {
        self.observe("link", |_, state| self.inner.link(state, folders))
    }

    /// Replaces links to folders of the project, from [`StoreOptions::link`], with
    /// copies of the task's own, so that it can write to them; to install packages,
    /// for example. The copies never land. Stop the task's processes that use the
    /// folders first. Folders that are the task's own already stay as they are.
    pub fn make_private(&self, folders: &[String]) -> Result<()> {
        self.inner.observe("make_private", Some(&self.id), |note| {
            let _task = self.inner.lock_task(&self.id)?;
            // Copying can take long, and only this task's folder changes. So the
            // others need not wait: not for this lock, and not for the store's.
            let guard = self.inner.lock()?;
            let state = self.load()?;
            drop(guard);
            note.agent(state.actor.as_ref());
            self.inner.make_private(&state, folders)
        })
    }

    /// The current clean merge, if there is one; after a restart, for example.
    pub fn merged(&self) -> Result<Option<Merged>> {
        let state = self.load()?;
        let (Status::Merged, Some(commit)) = (state.status, state.merged) else { return Ok(None) };
        let changes = self.inner.changes(&state.base, &commit)?;
        Ok(Some(Merged { changeset: state.id, commit, changes }))
    }

    /// Marks conflicts as resolved in the task folder. Refuses files that still
    /// have conflict markers. Returns the conflicts that are left.
    pub fn resolve(&self, paths: &[String]) -> Result<Vec<Conflict>> {
        self.observe("resolve", |note, state| {
            let left = self.inner.resolve(state, paths)?;
            note.conflicts(left.len());
            Ok(left)
        })
    }

    /// Writes a clean merge to the project: every file, or none.
    pub fn land(&self, merged: &Merged, options: LandOptions) -> Result<Landing> {
        self.observe("land", |note, state| {
            let landing = self.inner.land(state, merged, &options)?;
            note.landing(&landing);
            Ok(landing)
        })
    }

    /// Takes the last landing back out of the project, if none of its files
    /// changed since. The task folder keeps the changes.
    pub fn undo(&self) -> Result<Undo> {
        self.undo_for(None)
    }

    /// Like [`Changeset::undo`]; the history will name `actor` for it.
    pub fn undo_as(&self, actor: &Actor) -> Result<Undo> {
        actor.check()?;
        self.undo_for(Some(actor))
    }

    fn undo_for(&self, actor: Option<&Actor>) -> Result<Undo> {
        self.observe("undo", |note, state| {
            note.agent(actor);
            let undo = self.inner.undo(state, actor)?;
            match &undo {
                Undo::Undone(undone) => {
                    note.outcome("undone");
                    note.files(undone.changes.len());
                }
                Undo::ProjectChanged(_) => note.outcome("project_changed"),
            }
            Ok(undo)
        })
    }

    /// Deletes the task folder and its snapshots. What has landed stays.
    pub fn discard(self) -> Result<()> {
        self.observe("discard", |_, state| self.inner.remove(state))
    }
}
