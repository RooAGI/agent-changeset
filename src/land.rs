//! Changes many files of a folder as one operation that a crash or a
//! concurrent edit cannot leave half done.
//!
//! New versions are written to a staging folder on the same disk, then each
//! file is swapped into place. A swap also brings back what was there, so an
//! edit that landed a moment earlier is noticed, and put back, rather than
//! overwritten. The journal lives in the store; together with what is in the
//! staging folder it says how far an interrupted operation got.
//!
//! In the staging folder, `N.new` is the new version of file N until it is in
//! place, and `N.old` is the version it replaced.

use crate::error::Context;
use crate::failpoint;
use crate::fsx::{self, FileState, Parent, Root};
use crate::git::{Blob, BlobKind, BlobReader};
use crate::history::{Action, Log, Record};
use crate::path::{self, STAGE_DIR};
use crate::state::ChangesetState;
use crate::{Error, Result};
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const JOURNAL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// Nothing in the folder has changed.
    Staging,
    /// Files are being swapped in; may be finished or taken back.
    Swapping,
    /// Files are being put back.
    Reverting,
    /// All files are in place; only bookkeeping and cleanup are left.
    Applied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Op {
    path: String,
    before: FileState,
    after: FileState,
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    version: u32,
    id: String,
    root: PathBuf,
    phase: Phase,
    ops: Vec<Op>,
    /// Folders this operation has to create.
    new_folders: Vec<String>,
    /// The changeset's state once the files are in place.
    next: Option<ChangesetState>,
    /// What the history will say about it.
    record: Option<Record>,
}

/// The new version of a file.
pub(crate) enum New {
    Absent,
    Blob(Blob),
    Bytes { bytes: Vec<u8>, executable: bool },
}

pub(crate) struct Plan {
    pub path: String,
    pub before: FileState,
    pub after: New,
}

/// What stopped an operation. Nothing of it remains, except in `kept`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    /// Files that were not as expected.
    pub paths: Vec<String>,
    /// Files someone edited in the instant between being landed and being
    /// taken back. The edited version was left in place.
    pub kept: Vec<String>,
    /// Copies of versions that no longer have a place in the folder.
    pub rescued: Vec<PathBuf>,
}

pub(crate) enum Applied {
    Done { rescued: Vec<PathBuf> },
    Changed(Changed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Finished,
    TakenBack,
}

/// An interrupted operation that was completed or undone later.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovery {
    /// The folder it was changing: the project, or a task folder.
    pub folder: PathBuf,
    pub changeset: Option<String>,
    pub direction: Direction,
    pub changed: Changed,
}

/// Where journals and rescued files are kept.
pub(crate) struct Lander {
    pub journals: PathBuf,
    pub rescued: PathBuf,
    pub log: Log,
}

/// A unique name that starts with the time.
pub(crate) fn new_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    format!("{time:x}-{:x}-{:x}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn blob_state(blob: Option<&Blob>, blobs: &mut BlobReader) -> Result<FileState> {
    let Some(blob) = blob else { return Ok(FileState::Absent) };
    if blob.kind == BlobKind::Link {
        return Ok(FileState::Symlink { target: blobs.text(&blob.oid)? });
    }
    let mut hashing = fsx::Hashing::new(std::io::sink());
    blobs.copy(&blob.oid, &mut hashing)?;
    Ok(FileState::File { sha256: hashing.finish(), executable: blob.kind == BlobKind::Executable })
}

impl Lander {
    fn journal_path(&self, id: &str) -> PathBuf {
        self.journals.join(format!("{id}.json"))
    }

    fn save(&self, journal: &Journal) -> Result<()> {
        failpoint::hit()?;
        let bytes = serde_json::to_vec(journal).expect("a journal is plain data");
        fsx::write_durable(&self.journal_path(&journal.id), &bytes).context(|| "write the journal".into())?;
        failpoint::hit()
    }

    /// Changes all files in `plans`, or none. `next` and `record` are saved
    /// with them.
    pub fn apply(
        &self,
        root: &Root,
        mut plans: Vec<Plan>,
        blobs: Option<&mut BlobReader>,
        next: Option<ChangesetState>,
        record: Option<Record>,
        save_state: &dyn Fn(&ChangesetState) -> Result<()>,
    ) -> Result<Applied> {
        plans.sort_by(|a, b| a.path.cmp(&b.path));
        let deleted: Vec<(&str, &FileState)> = plans
            .iter()
            .filter(|plan| matches!(plan.after, New::Absent))
            .map(|plan| (plan.path.as_str(), &plan.before))
            .collect();
        let mut changed = Vec::new();
        for plan in &plans {
            path::check(&plan.path)?;
            let mut now = root.state(&plan.path).context(|| format!("read {}", plan.path))?;
            if plan.before == FileState::Absent && now != FileState::Absent {
                // The place may become free: a folder whose last files go, or a
                // file renamed only in case, which still answers to both names
                // on some systems. If not, creating the file will fail.
                let inside = format!("{}/", plan.path);
                let folded = plan.path.to_lowercase();
                if deleted.iter().any(|(path, before)| match now {
                    FileState::Directory => path.starts_with(&inside),
                    _ => path.to_lowercase() == folded && now.same(before),
                }) {
                    now = FileState::Absent;
                }
            }
            if !now.same(&plan.before) {
                if plan.before == FileState::Absent && !root.lists(&plan.path) {
                    return Err(Error::InvalidPath {
                        path: plan.path.clone(),
                        reason: "this system cannot hold it beside a file whose name differs only in letter case or accents",
                    });
                }
                changed.push(plan.path.clone());
            }
        }
        if !changed.is_empty() {
            return Ok(Applied::Changed(Changed { paths: changed, ..Default::default() }));
        }
        if plans.is_empty() {
            if let Some(next) = &next {
                save_state(next)?;
            }
            return Ok(Applied::Done { rescued: Vec::new() });
        }

        let mut journal = Journal {
            version: JOURNAL_VERSION,
            id: new_id(),
            root: root.path.clone(),
            phase: Phase::Staging,
            ops: Vec::new(),
            new_folders: Vec::new(),
            next,
            record,
        };
        self.save(&journal)?;
        let staged = stage(root, &mut journal, plans, blobs).and_then(|stage| {
            journal.phase = Phase::Swapping;
            self.save(&journal)?;
            Ok(stage)
        });
        let stage = match staged {
            Ok(stage) => stage,
            Err(Error::Stopped) => return Err(Error::Stopped),
            Err(error) => {
                self.clean(root, &journal)?;
                return Err(error);
            }
        };
        let swap = Swap { root, stage, ops: &journal.ops, new_folders: &journal.new_folders };
        let stopped = match swap.forward() {
            Ok(None) => {
                let rescued = self.rescue(&swap, &journal.id, false)?;
                // Windows does not delete a folder that is open.
                drop(swap);
                journal.phase = Phase::Applied;
                self.save(&journal)?;
                self.finish(root, &journal, false, save_state)?;
                return Ok(Applied::Done { rescued });
            }
            Ok(Some(path)) => Ok(path),
            Err(Error::Stopped) => return Err(Error::Stopped),
            Err(error) => Err(error),
        };
        drop(swap);
        let mut changed = self.revert(root, &mut journal, false)?;
        changed.paths.push(stopped?);
        Ok(Applied::Changed(changed))
    }

    fn revert(&self, root: &Root, journal: &mut Journal, recovering: bool) -> Result<Changed> {
        journal.phase = Phase::Reverting;
        self.save(journal)?;
        let stage = open_stage(root, &journal.id)?;
        let swap = Swap { root, stage, ops: &journal.ops, new_folders: &journal.new_folders };
        let kept = swap.backward()?;
        let rescued = self.rescue(&swap, &journal.id, true)?;
        drop(swap);
        if recovering {
            self.record_taken_back(journal)?;
        }
        self.clean(root, journal)?;
        Ok(Changed { paths: Vec::new(), kept, rescued })
    }

    fn finish(
        &self,
        root: &Root,
        journal: &Journal,
        recovering: bool,
        save_state: &dyn Fn(&ChangesetState) -> Result<()>,
    ) -> Result<()> {
        if let Some(next) = &journal.next {
            save_state(next)?;
        }
        match &journal.record {
            Some(record) if recovering => {
                self.log.append_once(&Record { recovered: true, ..record.clone() })?;
            }
            Some(record) => self.log.append(record)?,
            None => {}
        }
        self.clean(root, journal)
    }

    fn record_taken_back(&self, journal: &Journal) -> Result<()> {
        let Some(record) = &journal.record else { return Ok(()) };
        self.log.append_once(&Record {
            action: Action::TakenBack,
            changes: Vec::new(),
            recovered: true,
            ..record.clone()
        })
    }

    /// Removes the staging folder, then the journal that names it.
    fn clean(&self, root: &Root, journal: &Journal) -> Result<()> {
        failpoint::hit()?;
        let what = || "remove the staging folder".to_string();
        if let Ok(parent) = root.dir().open_dir_nofollow(STAGE_DIR) {
            match parent.remove_dir_all(&journal.id) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e).context(what),
                _ => {}
            }
            drop(parent);
            // Fails if another operation, or resolution files, are in it.
            let _ = root.dir().remove_dir(STAGE_DIR);
            root.sync_dir(None);
        }
        failpoint::hit()?;
        std::fs::remove_file(self.journal_path(&journal.id)).context(|| "remove the journal".into())
    }

    /// Copies old versions that would otherwise be lost: ones a program was
    /// still writing to when they were replaced and, after a revert, ones whose
    /// place was taken by a newer edit.
    fn rescue(&self, swap: &Swap, id: &str, reverted: bool) -> Result<Vec<PathBuf>> {
        let Some(stage) = &swap.stage else { return Ok(Vec::new()) };
        let mut rescued = Vec::new();
        for (index, op) in swap.ops.iter().enumerate() {
            let name = format!("{index}.old");
            let what = || format!("save a copy of {}", op.path);
            let state = fsx::state_in(stage, &name).context(what)?;
            if state == FileState::Absent || (state.same(&op.before) && !reverted) {
                continue;
            }
            let copy = self.rescued.join(id).join(&op.path);
            std::fs::create_dir_all(copy.parent().expect("has a file name")).context(what)?;
            match &state {
                FileState::File { .. } => {
                    let mut from = fsx::open_regular(stage, &name).context(what)?;
                    let mut to = std::fs::File::create(&copy).context(what)?;
                    std::io::copy(&mut from, &mut to).context(what)?;
                    to.sync_all().context(what)?;
                }
                FileState::Symlink { target } => std::fs::write(&copy, target).context(what)?,
                _ => continue,
            }
            rescued.push(copy);
        }
        if !rescued.is_empty() {
            let what = || "flush the saved copies".to_string();
            fsx::flush_tree(&self.rescued.join(id), &self.rescued).context(what)?;
        }
        Ok(rescued)
    }

    pub fn pending(&self) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&self.journals).context(|| "list journals".into())? {
            let path = entry.context(|| "list journals".into())?.path();
            if path.extension().is_some_and(|extension| extension == "json") {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// Completes or takes back the operation a journal describes.
    pub fn recover(
        &self,
        path: &Path,
        save_state: &dyn Fn(&ChangesetState) -> Result<()>,
    ) -> Result<Recovery> {
        let unusable = |reason: String| Error::Store { path: path.to_path_buf(), reason };
        let bytes = std::fs::read(path).context(|| "read a journal".into())?;
        let mut journal: Journal = serde_json::from_slice(&bytes).map_err(|e| unusable(e.to_string()))?;
        if journal.version != JOURNAL_VERSION {
            return Err(unusable(format!("journal version {} is not known", journal.version)));
        }
        let mut recovery = Recovery {
            folder: journal.root.clone(),
            changeset: journal.next.as_ref().map(|next| next.id.clone()),
            direction: Direction::TakenBack,
            changed: Changed::default(),
        };
        let root = match Root::open(&journal.root) {
            Ok(root) => root,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // The folder is gone, and everything in it.
                std::fs::remove_file(path).context(|| "remove the journal".into())?;
                return Ok(recovery);
            }
            Err(e) => return Err(e).context(|| format!("open {}", journal.root.display())),
        };
        match journal.phase {
            Phase::Staging => {
                self.record_taken_back(&journal)?;
                self.clean(&root, &journal)?;
            }
            Phase::Reverting => recovery.changed = self.revert(&root, &mut journal, true)?,
            Phase::Applied => {
                recovery.direction = Direction::Finished;
                self.finish(&root, &journal, true, save_state)?;
            }
            Phase::Swapping => {
                let stage = open_stage(&root, &journal.id)?;
                let swap = Swap { root: &root, stage, ops: &journal.ops, new_folders: &journal.new_folders };
                let mut blocked = swap.blocked()?;
                if blocked.is_empty() {
                    match swap.forward() {
                        Ok(None) => {
                            recovery.changed.rescued = self.rescue(&swap, &journal.id, false)?;
                            drop(swap);
                            recovery.direction = Direction::Finished;
                            journal.phase = Phase::Applied;
                            self.save(&journal)?;
                            self.finish(&root, &journal, true, save_state)?;
                            return Ok(recovery);
                        }
                        Ok(Some(path)) => blocked.push(path),
                        Err(Error::Stopped) => return Err(Error::Stopped),
                        Err(_) => {}
                    }
                }
                drop(swap);
                recovery.changed = self.revert(&root, &mut journal, true)?;
                recovery.changed.paths = blocked;
            }
        }
        Ok(recovery)
    }
}

fn open_stage(root: &Root, id: &str) -> Result<Option<Dir>> {
    let open = || root.dir().open_dir_nofollow(STAGE_DIR)?.open_dir_nofollow(id);
    match open() {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context(|| "open the staging folder".into()),
    }
}

fn stage(root: &Root, journal: &mut Journal, plans: Vec<Plan>, mut blobs: Option<&mut BlobReader>) -> Result<Option<Dir>> {
    let what = || "create the staging folder".to_string();
    match root.dir().create_dir(STAGE_DIR) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e).context(what),
        _ => {}
    }
    let parent = root.dir().open_dir_nofollow(STAGE_DIR).context(what)?;
    parent.create_dir(&journal.id).context(what)?;
    let stage = parent.open_dir_nofollow(&journal.id).context(what)?;
    let mut folders = BTreeSet::new();
    for (index, plan) in plans.into_iter().enumerate() {
        failpoint::hit()?;
        let what = || format!("write the new version of {}", plan.path);
        let name = format!("{index}.new");
        let link = match &plan.after {
            New::Blob(blob) if blob.kind == BlobKind::Link => {
                Some(blobs.as_mut().expect("blobs need a reader").text(&blob.oid)?)
            }
            _ => None,
        };
        let after = match (&plan.after, link) {
            (New::Absent, _) => FileState::Absent,
            (_, Some(target)) => {
                fsx::make_link(&stage, &target, &name).context(what)?;
                FileState::Symlink { target }
            }
            (new, None) => {
                let mut file = fsx::create_new(&stage, &name).context(what)?;
                let mut hashing = fsx::Hashing::new(&mut file);
                let executable = match new {
                    New::Blob(blob) => {
                        blobs.as_mut().expect("blobs need a reader").copy(&blob.oid, &mut hashing)?;
                        blob.kind == BlobKind::Executable
                    }
                    New::Bytes { bytes, executable } => {
                        hashing.write_all(bytes).context(what)?;
                        *executable
                    }
                    New::Absent => unreachable!("handled above"),
                };
                let sha256 = hashing.finish();
                let like = match plan.before {
                    FileState::File { .. } => root.state_shallow(&plan.path).context(what)?,
                    _ => None,
                };
                fsx::set_mode(&file, like.as_ref(), executable).context(what)?;
                fsx::sync_file(&file).context(what)?;
                FileState::File { sha256, executable }
            }
        };
        if plan.before == FileState::Absent {
            folders.extend(root.missing_parents(&plan.path).context(what)?);
        }
        journal.ops.push(Op { path: plan.path, before: plan.before, after });
    }
    journal.new_folders = folders.into_iter().collect();
    fsx::sync_dir(&stage);
    fsx::sync_dir(&parent);
    root.sync_dir(None);
    Ok(Some(stage))
}

struct Swap<'a> {
    root: &'a Root,
    /// None if someone deleted the staging folder.
    stage: Option<Dir>,
    ops: &'a [Op],
    new_folders: &'a [String],
}

impl Swap<'_> {
    /// Deletions first, deepest first, so files and folders can trade places;
    /// then replacements, then new files.
    fn order(&self) -> Vec<usize> {
        let rank = |op: &Op| match (&op.before, &op.after) {
            (_, FileState::Absent) => 0,
            (FileState::Absent, _) => 2,
            _ => 1,
        };
        let mut order: Vec<usize> = (0..self.ops.len()).collect();
        order.sort_by_key(|&index| rank(&self.ops[index]));
        let deletions = order.partition_point(|&index| rank(&self.ops[index]) == 0);
        order[..deletions].reverse();
        order
    }

    fn staged(&self, name: &str) -> std::io::Result<FileState> {
        match &self.stage {
            Some(stage) => fsx::state_in(stage, name),
            None => Ok(FileState::Absent),
        }
    }

    fn has(&self, name: &str) -> std::io::Result<bool> {
        match &self.stage {
            Some(stage) => Ok(fsx::stat(stage, name)?.is_some()),
            None => Ok(false),
        }
    }

    /// Files not swapped yet that are no longer as the journal expects.
    fn blocked(&self) -> Result<Vec<String>> {
        let mut blocked = Vec::new();
        for (index, op) in self.ops.iter().enumerate() {
            let what = || format!("read {}", op.path);
            let (new, old) = (format!("{index}.new"), format!("{index}.old"));
            let has_old = self.has(&old).context(what)?;
            let has_new = self.has(&new).context(what)?;
            let now = self.root.state(&op.path).context(what)?;
            let fine = match (&op.before, &op.after) {
                (_, FileState::Absent) => has_old || now.same(&op.before),
                (FileState::Absent, _) => {
                    !has_new || now.same(&op.after) || matches!(now, FileState::Absent | FileState::Directory)
                }
                _ if has_old => !has_new || now == FileState::Absent || now.same(&op.after),
                _ if has_new => {
                    now.same(&op.before) || !self.staged(&new).context(what)?.same(&op.after)
                }
                _ => now.same(&op.after),
            };
            if !fine {
                blocked.push(op.path.clone());
            }
        }
        Ok(blocked)
    }

    /// Swaps in every file not swapped yet. Returns the first path that was not
    /// as expected; that file is already put back.
    fn forward(&self) -> Result<Option<String>> {
        let mut folders = BTreeSet::new();
        for index in self.order() {
            failpoint::hit()?;
            let op = &self.ops[index];
            if !self.swap_in(index, op).context(|| format!("change {}", op.path))?? {
                return Ok(Some(op.path.clone()));
            }
            folders.insert(path::parent(&op.path));
        }
        failpoint::hit()?;
        folders.extend(self.new_folders.iter().map(|folder| path::parent(folder)));
        for folder in folders {
            self.root.sync_dir(folder);
        }
        Ok(None)
    }

    fn swap_in(&self, index: usize, op: &Op) -> std::io::Result<Result<bool>> {
        // Only a failpoint makes the inner result an error.
        macro_rules! step {
            () => {
                if let Err(stop) = failpoint::hit() {
                    return Ok(Err(stop));
                }
            };
        }
        let (new, old) = (&format!("{index}.new"), &format!("{index}.old"));
        let Some(stage) = &self.stage else { return Ok(Ok(self.root.state(&op.path)?.same(&op.after))) };
        let is_old = |state: FileState| state.same(&op.before);
        if op.after == FileState::Absent {
            if !self.has(old)? {
                let Parent::Found(dir, name) = self.root.parent(&op.path)? else { return Ok(Ok(false)) };
                match dir.rename(name, stage, old) {
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Ok(false)),
                    other => other?,
                }
                step!();
                if !is_old(self.staged(old)?) {
                    fsx::rename_new(stage, old, &dir, name)?;
                    return Ok(Ok(false));
                }
            }
            self.root.prune(path::parent(&op.path));
            return Ok(Ok(true));
        }
        if op.before == FileState::Absent {
            if !self.has(new)? {
                return Ok(Ok(true));
            }
            let Some((dir, name)) = self.root.make_parent(&op.path)? else { return Ok(Ok(false)) };
            step!();
            return match fsx::rename_new(stage, new, &dir, name) {
                Err(e) if matches!(e.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty | ErrorKind::IsADirectory) => {
                    // A hard link left by an interrupted rename is ours.
                    let ours = fsx::state_in(&dir, name)?.same(&op.after);
                    if ours {
                        stage.remove_file(new)?;
                    }
                    Ok(Ok(ours))
                }
                Err(e) => Err(e),
                Ok(()) => Ok(Ok(true)),
            };
        }
        let Parent::Found(dir, name) = self.root.parent(&op.path)? else {
            return Ok(Ok(self.has(old)? && !self.has(new)?));
        };
        if !self.has(old)? {
            let staged = self.staged(new)?;
            if staged == FileState::Absent {
                return Ok(Ok(self.root.state(&op.path)?.same(&op.after)));
            }
            if staged.same(&op.after) {
                match fsx::exchange(stage, new, &dir, name) {
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Ok(false)),
                    Err(e) => return Err(e),
                    Ok(true) => {
                        step!();
                        if !is_old(self.staged(new)?) {
                            fsx::exchange(stage, new, &dir, name)?;
                            return Ok(Ok(false));
                        }
                        stage.rename(new, stage, old)?;
                    }
                    Ok(false) => match dir.rename(name, stage, old) {
                        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Ok(false)),
                        other => other?,
                    },
                }
            } else {
                // Swapped before an interruption, but not renamed yet.
                stage.rename(new, stage, old)?;
            }
            step!();
        }
        if self.has(new)? {
            // The system has no swap: the old version is out, the new one not in.
            if !is_old(self.staged(old)?) {
                fsx::rename_new(stage, old, &dir, name)?;
                return Ok(Ok(false));
            }
            match fsx::rename_new(stage, new, &dir, name) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let ours = fsx::state_in(&dir, name)?.same(&op.after);
                    if ours {
                        stage.remove_file(new)?;
                    }
                    return Ok(Ok(ours));
                }
                other => other?,
            }
        }
        Ok(Ok(is_old(self.staged(old)?)))
    }

    /// Puts back every file that was swapped in and not edited since. Returns
    /// the ones that were edited.
    fn backward(&self) -> Result<Vec<String>> {
        let mut kept = Vec::new();
        let mut order = self.order();
        order.reverse();
        let mut folders = BTreeSet::new();
        for index in order {
            failpoint::hit()?;
            let op = &self.ops[index];
            if !self.swap_out(index, op).context(|| format!("put back {}", op.path))? {
                kept.push(op.path.clone());
            }
            if op.before == FileState::Absent {
                // Only folders this operation made may go again.
                let mut folder = path::parent(&op.path);
                while let Some(path) = folder.filter(|path| self.new_folders.iter().any(|new| new == path)) {
                    if let Ok(Parent::Found(dir, name)) = self.root.parent(path) {
                        let _ = dir.remove_dir(name);
                    }
                    folder = path::parent(path);
                }
            }
            folders.insert(path::parent(&op.path));
        }
        for folder in folders {
            self.root.sync_dir(folder);
        }
        kept.sort();
        Ok(kept)
    }

    fn swap_out(&self, index: usize, op: &Op) -> std::io::Result<bool> {
        let (new, old) = (&format!("{index}.new"), &format!("{index}.old"));
        let Some(stage) = &self.stage else {
            return Ok(!self.root.state(&op.path)?.same(&op.after));
        };
        if op.before == FileState::Absent {
            if self.has(new)? {
                return Ok(true);
            }
            let Parent::Found(dir, name) = self.root.parent(&op.path)? else { return Ok(true) };
            match dir.rename(name, stage, new) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(true),
                other => other?,
            }
            if self.staged(new)?.same(&op.after) {
                return Ok(true);
            }
            fsx::rename_new(stage, new, &dir, name)?;
            return Ok(false);
        }
        if !self.has(old)? {
            if op.after == FileState::Absent || self.staged(new)?.same(&op.after) || !self.has(new)? {
                return Ok(true);
            }
            stage.rename(new, stage, old)?;
        }
        if op.after != FileState::Absent && !self.has(new)? {
            let Parent::Found(dir, name) = self.root.parent(&op.path)? else { return Ok(false) };
            // Take the new version out. If it was edited, that edit stays.
            match dir.rename(name, stage, new) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
                other => other?,
            }
            if !self.staged(new)?.same(&op.after) {
                fsx::rename_new(stage, new, &dir, name)?;
                return Ok(false);
            }
        }
        let Some((dir, name)) = self.root.make_parent(&op.path)? else { return Ok(false) };
        match fsx::rename_new(stage, old, &dir, name) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            other => other.map(|()| true),
        }
    }
}
