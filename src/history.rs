//! Who changed which project files, and when.
//!
//! Records are lines of JSON in an append-only file. A landing's record is part
//! of its journal, so a crash cannot leave one without the other. The versions
//! a record names are kept in the private repository for a while.

use crate::error::Context;
use crate::git::{self, Blob, BlobKind, Git};
use crate::store::{ChangeKind, StoreOptions};
use crate::{failpoint, fsx, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PINS: &str = "refs/history/";
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// Settings for the history.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct HistoryOptions {
    /// How long to keep both versions of each changed file, for showing what
    /// changed in it. 0 keeps none. The records themselves are kept until the
    /// store is destroyed.
    pub keep_contents_days: u32,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        HistoryOptions { keep_contents_days: 30 }
    }
}

/// Who makes a change, in the application's own terms. The library records
/// this; it cannot check it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub agent: String,
    /// Anything else to find changes by, such as a run or a model.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

impl Actor {
    pub fn new(agent: impl Into<String>) -> Self {
        Actor { agent: agent.into(), labels: BTreeMap::new() }
    }

    pub fn label(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.labels.insert(name.into(), value.into());
        self
    }

    pub(crate) fn check(&self) -> Result<()> {
        let fine = |text: &str, most: usize| {
            !text.is_empty() && text.len() <= most && !text.chars().any(char::is_control)
        };
        if fine(&self.agent, 256)
            && self.labels.len() <= 32
            && self.labels.iter().all(|(name, value)| fine(name, 64) && fine(value, 1024))
        {
            return Ok(());
        }
        Err(Error::InvalidOptions(
            "an agent needs 1 to 256 characters, and at most 32 labels with names of 1 to 64 and values of 1 to 1024".into(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Action {
    /// A changeset was landed.
    Landed,
    /// A landing was undone.
    Undone,
    /// Files were edited directly; see [`Store::apply`](crate::Store::apply).
    Edited,
    /// Files changed without this library. Noticed when the project was next
    /// read, between `since_ms` and `time_ms`.
    Outside,
    /// An operation was interrupted, and later taken back. It changed nothing.
    TakenBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    pub before: Option<Blob>,
    pub after: Option<Blob>,
    /// Whether the file is one that snapshots leave out, such as `.env`. Its
    /// versions are then not recorded.
    #[serde(default)]
    pub withheld: bool,
}

impl FileChange {
    pub(crate) fn new(path: String, before: Option<Blob>, after: Option<Blob>) -> Self {
        let kind = match (&before, &after) {
            (None, _) => ChangeKind::Added,
            (_, None) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        FileChange { path, kind, before, after, withheld: false }
    }
}

/// One operation that changed the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub time_ms: u64,
    pub action: Action,
    pub changeset: Option<String>,
    /// None if the application did not say, or for outside changes.
    pub actor: Option<Actor>,
    pub changes: Vec<FileChange>,
    /// For outside changes: when the project was last seen without them.
    pub since_ms: Option<u64>,
    /// Whether it was completed or taken back after an interruption.
    pub recovered: bool,
}

impl Record {
    pub(crate) fn new(action: Action, changeset: Option<&str>, actor: Option<&Actor>, changes: Vec<FileChange>) -> Self {
        Record {
            id: crate::land::new_id(),
            time_ms: now_ms(),
            action,
            changeset: changeset.map(String::from),
            actor: actor.cloned(),
            changes,
            since_ms: None,
            recovered: false,
        }
    }
}

/// Which records to return. Every field that is set must match.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct HistoryQuery {
    pub agent: Option<String>,
    /// Labels the agent must have, with these values.
    pub labels: BTreeMap<String, String>,
    pub changeset: Option<String>,
    /// A file, or a folder and everything in it. Records then list only the
    /// changes that match.
    pub path: Option<String>,
    pub action: Option<Action>,
    /// The earliest time, in milliseconds since 1970.
    pub since_ms: Option<u64>,
    /// The time to stop before.
    pub until_ms: Option<u64>,
    /// The most records to return, counting from the newest.
    pub limit: Option<usize>,
}

impl HistoryQuery {
    fn select(&self, mut record: Record) -> Option<Record> {
        let is = |wanted: &Option<String>, found: Option<&String>| wanted.is_none() || wanted.as_ref() == found;
        let actor = record.actor.as_ref();
        let fits = is(&self.agent, actor.map(|actor| &actor.agent))
            && self.labels.iter().all(|(name, value)| actor.and_then(|a| a.labels.get(name)) == Some(value))
            && is(&self.changeset, record.changeset.as_ref())
            && self.action.is_none_or(|action| action == record.action)
            && self.since_ms.is_none_or(|since| record.time_ms >= since)
            && self.until_ms.is_none_or(|until| record.time_ms < until);
        if !fits {
            return None;
        }
        if let Some(path) = &self.path {
            let path = path.trim_end_matches('/');
            let folder = format!("{path}/");
            if !path.is_empty() {
                record.changes.retain(|change| change.path == path || change.path.starts_with(&folder));
                if record.changes.is_empty() {
                    return None;
                }
            }
        }
        Some(record)
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

/// The project as it was last read, and how long the log was then.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Seen {
    pub commit: String,
    pub time_ms: u64,
    pub log_length: u64,
}

/// The file with the records.
#[derive(Debug, Clone)]
pub(crate) struct Log {
    folder: PathBuf,
}

impl Log {
    pub fn new(folder: PathBuf) -> Log {
        Log { folder }
    }

    fn file(&self) -> PathBuf {
        self.folder.join("log.jsonl")
    }

    /// Creates the file; needs the store's lock, as does everything that writes.
    pub fn create(&self) -> Result<()> {
        if self.file().exists() {
            return Ok(());
        }
        fsx::write_durable(&self.file(), b"").context(|| "create the history".into())
    }

    pub fn append(&self, record: &Record) -> Result<()> {
        failpoint::hit()?;
        let what = || "write the history".to_string();
        let mut line = serde_json::to_vec(record).expect("a record is plain data");
        line.push(b'\n');
        let mut file = std::fs::File::options().read(true).write(true).open(self.file()).context(what)?;
        // A write that a crash cut short is not a record; its journal is still
        // there, so it is written again.
        let end = complete_length(&mut file).context(what)?;
        file.set_len(end).and_then(|()| file.seek(SeekFrom::Start(end))).context(what)?;
        let (start, rest) = line.split_at(line.len() / 2);
        file.write_all(start).context(what)?;
        failpoint::hit()?;
        file.write_all(rest).context(what)?;
        if fsx::FLUSH {
            file.sync_all().context(what)?;
        }
        failpoint::hit()
    }

    /// Like `append`, for a record that may have been written already.
    pub fn append_once(&self, record: &Record) -> Result<()> {
        if self.read(0)?.iter().any(|old| old.id == record.id) {
            return Ok(());
        }
        self.append(record)
    }

    pub fn length(&self) -> Result<u64> {
        let what = || "read the history".to_string();
        complete_length(&mut std::fs::File::open(self.file()).context(what)?).context(what)
    }

    pub fn read(&self, from: u64) -> Result<Vec<Record>> {
        let mut records = Vec::new();
        self.each(from, |record| records.push(record))?;
        Ok(records)
    }

    fn each(&self, from: u64, mut use_record: impl FnMut(Record)) -> Result<()> {
        let what = || "read the history".to_string();
        let mut file = match std::fs::File::open(self.file()) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            other => other.context(what)?,
        };
        file.seek(SeekFrom::Start(from)).context(what)?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).context(what)? > 0 {
            // An unfinished last line is still being written.
            if line.last() == Some(&b'\n') {
                use_record(serde_json::from_slice(&line).map_err(|e| Error::Store {
                    path: self.file(),
                    reason: format!("a history record cannot be read: {e}"),
                })?);
            }
            line.clear();
        }
        Ok(())
    }

    pub fn seen(&self) -> Result<Option<Seen>> {
        match std::fs::read(self.folder.join("seen.json")) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context(|| "read the history".into()),
            // Rebuilt if damaged; only the notice of outside changes is lost.
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        }
    }

    pub fn set_seen(&self, seen: &Seen) -> Result<()> {
        let bytes = serde_json::to_vec(seen).expect("plain data");
        fsx::write_durable(&self.folder.join("seen.json"), &bytes).context(|| "write the history".into())
    }

    /// True at most once a day.
    pub fn cleanup_due(&self) -> bool {
        let file = self.folder.join("cleaned");
        let last = std::fs::read_to_string(&file).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
        if now_ms().saturating_sub(last) < DAY_MS {
            return false;
        }
        std::fs::write(&file, now_ms().to_string()).is_ok()
    }
}

/// The length of a log without an unfinished last line.
fn complete_length(file: &mut std::fs::File) -> std::io::Result<u64> {
    let mut end = file.seek(SeekFrom::End(0))?;
    let mut buffer = [0; 4096];
    while end > 0 {
        let start = end.saturating_sub(buffer.len() as u64);
        let part = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(part)?;
        if let Some(at) = part.iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + at as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

/// Keeps the versions a record names from being cleaned up.
pub(crate) fn pin(git: &Git, options: HistoryOptions, id: &str, before: &str, after: &str) -> Result<()> {
    if options.keep_contents_days == 0 {
        return Ok(());
    }
    git.set_refs(&[(&format!("{PINS}{id}/before"), before), (&format!("{PINS}{id}/after"), after)])
}

pub(crate) fn unpin(git: &Git, id: &str) -> Result<()> {
    git.delete_refs(&[format!("{PINS}{id}/before"), format!("{PINS}{id}/after")])
}

/// Lets go of versions older than the options allow. Says whether there were any.
pub(crate) fn expire(git: &Git, options: HistoryOptions) -> Result<bool> {
    let keep = Duration::from_secs(u64::from(options.keep_contents_days) * DAY_MS / 1000);
    let cutoff = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_sub(keep)
        .as_nanos();
    let old: Vec<String> = git
        .refs(PINS)?
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| {
            // Ids start with their time.
            let time = name[PINS.len()..].split('-').next().and_then(|time| u128::from_str_radix(time, 16).ok());
            time.is_none_or(|time| time < cutoff)
        })
        .collect();
    git.delete_refs(&old)?;
    Ok(!old.is_empty())
}

pub(crate) fn query(log: &Log, query: &HistoryQuery) -> Result<Vec<Record>> {
    let mut found = std::collections::VecDeque::new();
    let limit = query.limit.unwrap_or(usize::MAX);
    log.each(0, |record| {
        if let Some(record) = query.select(record) {
            found.push_back(record);
            if found.len() > limit {
                found.pop_front();
            }
        }
    })?;
    let mut found = Vec::from(found);
    found.reverse();
    Ok(found)
}

/// The changed part of a patch that adds or removes all of a file.
fn whole(git: &Git, blob: &Blob, sign: char) -> Result<String> {
    let mut bytes = Vec::new();
    git.blobs()?.copy(&blob.oid, &mut bytes)?;
    if bytes.is_empty() {
        return Ok(String::new());
    }
    // git's own test for binary files.
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return Ok("Binary".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let count = match text.split_inclusive('\n').count() {
        1 => "1".to_string(),
        count => format!("1,{count}"),
    };
    let mut body = if sign == '+' { format!("@@ -0,0 +{count} @@\n") } else { format!("@@ -{count} +0,0 @@\n") };
    for line in text.split_inclusive('\n') {
        body.push(sign);
        body += line;
    }
    if !text.ends_with('\n') {
        body += "\n\\ No newline at end of file\n";
    }
    Ok(body)
}

pub(crate) fn diff(log: &Log, git: &Git, id: &str, path: &str) -> Result<String> {
    let mut change = None;
    log.each(0, |record| {
        if record.id == id {
            change = record.changes.into_iter().find(|change| change.path == path);
        }
    })?;
    let change = change.ok_or_else(|| Error::NotFound(format!("{id} {path}")))?;
    let versions = [&change.before, &change.after];
    let kept = !change.withheld && versions.iter().all(|v| v.as_ref().is_none_or(|v| git.has(&v.oid)));
    if !kept {
        return Err(Error::ContentsNotKept(path.to_string()));
    }
    let body = match (&change.before, &change.after) {
        (Some(before), Some(after)) => git.diff(&before.oid, &after.oid)?,
        (Some(blob), None) => whole(git, blob, '-')?,
        (None, Some(blob)) => whole(git, blob, '+')?,
        (None, None) => String::new(),
    };
    let quoted = git::quote(path);
    let name = if quoted.len() == path.len() + 2 { path } else { &quoted };
    let side = |letter: &str, version: &Option<Blob>| match version {
        Some(_) => format!("{letter}/{name}"),
        None => "/dev/null".into(),
    };
    let mode = |version: &Option<Blob>| version.as_ref().map(|blob| match blob.kind {
        BlobKind::File => "100644",
        BlobKind::Executable => "100755",
        BlobKind::Link => "120000",
    });
    let mut text = format!("diff --git a/{name} b/{name}\n");
    match (mode(&change.before), mode(&change.after)) {
        (None, Some(new)) => text += &format!("new file mode {new}\n"),
        (Some(old), None) => text += &format!("deleted file mode {old}\n"),
        (Some(old), Some(new)) if old != new => text += &format!("old mode {old}\nnew mode {new}\n"),
        _ => {}
    }
    if body.starts_with("@@") {
        text += &format!("--- {}\n+++ {}\n", side("a", &change.before), side("b", &change.after));
        text += &body;
    } else if !body.is_empty() {
        text += "Binary files differ\n";
    }
    Ok(text)
}

/// Reads the history of a project without changing anything, or waiting for
/// running operations.
pub struct History {
    log: Log,
    git: Git,
}

impl History {
    pub fn open(options: &StoreOptions) -> Result<History> {
        let root = fsx::canonical(&options.project_root)
            .context(|| format!("open {}", options.project_root.display()))?;
        let data = fsx::canonical(&options.data_dir).context(|| "open the data folder".into())?;
        let folder = crate::store::store_folder(&data, &root);
        if !folder.join("format").exists() {
            return Err(Error::NotFound(format!("the store of {}", root.display())));
        }
        crate::store::check_format(&folder)?;
        let git = options.git.clone().unwrap_or_else(|| PathBuf::from("git"));
        Ok(History { log: Log::new(self::folder(&folder)), git: Git::existing(&git, &folder.join(OBJECTS)) })
    }

    /// The matching records, newest first.
    pub fn query(&self, query: &HistoryQuery) -> Result<Vec<Record>> {
        self::query(&self.log, query)
    }

    /// What a record changed in one file, as a patch.
    pub fn diff(&self, record: &str, path: &str) -> Result<String> {
        diff(&self.log, &self.git, record, path)
    }
}

pub(crate) const OBJECTS: &str = "objects.git";

pub(crate) fn folder(store: &Path) -> PathBuf {
    store.join("history")
}
