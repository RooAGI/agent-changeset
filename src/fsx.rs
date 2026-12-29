//! File access inside one folder that never follows a symlink.
//!
//! Every path is opened one name at a time from a handle on the folder, so a
//! process that swaps a folder for a symlink at any moment gets an error, not
//! a write somewhere else.

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, Metadata, OpenOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// What is at a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileState {
    Absent,
    File { sha256: String, executable: bool },
    Symlink { target: String },
    Directory,
    /// A socket, device or pipe.
    Special,
}

impl FileState {
    /// Equality, except where the system does not record a difference.
    pub(crate) fn same(&self, other: &FileState) -> bool {
        match (self, other) {
            (FileState::File { sha256: a, .. }, FileState::File { sha256: b, .. })
                if cfg!(windows) =>
            {
                a == b
            }
            _ => self == other,
        }
    }
}

/// The real path, without the `\\\\?\\` prefix that git on Windows rejects.
pub(crate) fn canonical(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(plain) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        if !plain.starts_with("UNC") {
            return Ok(PathBuf::from(plain));
        }
    }
    Ok(path)
}

pub(crate) struct Root {
    dir: Dir,
    pub path: PathBuf,
}

pub(crate) enum Parent<'p> {
    /// The parent folder, and the file's name in it.
    Found(Dir, &'p str),
    Missing,
    /// A parent is a file or symlink.
    Blocked,
}

impl Root {
    pub fn open(path: &Path) -> io::Result<Root> {
        let path = canonical(path)?;
        Ok(Root { dir: Dir::open_ambient_dir(&path, ambient_authority())?, path })
    }

    pub fn dir(&self) -> &Dir {
        &self.dir
    }

    pub fn parent<'p>(&self, path: &'p str) -> io::Result<Parent<'p>> {
        let mut dir = self.dir.try_clone()?;
        let mut names = path.split('/').peekable();
        while let Some(name) = names.next() {
            if names.peek().is_none() {
                return Ok(Parent::Found(dir, name));
            }
            dir = match dir.open_dir_nofollow(name) {
                Ok(next) => next,
                Err(error) => {
                    return match dir.symlink_metadata(name) {
                        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Parent::Missing),
                        Ok(meta) if !meta.is_dir() => Ok(Parent::Blocked),
                        _ => Err(error),
                    }
                }
            };
        }
        Ok(Parent::Missing)
    }

    /// The parent folder, created if needed. `Ok(None)` if something else is in the way.
    pub fn make_parent<'p>(&self, path: &'p str) -> io::Result<Option<(Dir, &'p str)>> {
        if let Some(folder) = crate::path::parent(path) {
            if !self.make_dir(folder)? {
                return Ok(None);
            }
        }
        match self.parent(path)? {
            Parent::Found(dir, name) => Ok(Some((dir, name))),
            _ => Ok(None),
        }
    }

    fn make_dir(&self, path: &str) -> io::Result<bool> {
        let mut dir = self.dir.try_clone()?;
        for name in path.split('/') {
            match dir.create_dir(name) {
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            dir = match dir.open_dir_nofollow(name) {
                Ok(next) => next,
                Err(error) => {
                    return match dir.symlink_metadata(name) {
                        Ok(meta) if !meta.is_dir() => Ok(false),
                        _ => Err(error),
                    }
                }
            };
        }
        Ok(true)
    }

    /// The folder at `path`, for paths in it. None if something else is there.
    pub fn folder(&self, path: &str) -> io::Result<Option<Root>> {
        let Parent::Found(dir, name) = self.parent(path)? else { return Ok(None) };
        match dir.open_dir_nofollow(name) {
            Ok(dir) => Ok(Some(Root { dir, path: self.path.join(path) })),
            Err(error) => match stat(&dir, name)? {
                Some(meta) if meta.is_dir() => Err(error),
                _ => Ok(None),
            },
        }
    }

    /// Like [`Root::folder`], created if needed.
    pub fn make_folder(&self, path: &str) -> io::Result<Root> {
        if self.make_dir(path)? {
            if let Some(folder) = self.folder(path)? {
                return Ok(folder);
            }
        }
        Err(io::Error::new(ErrorKind::AlreadyExists, "something else is where a folder should go"))
    }

    /// Parent folders of `path` that do not exist yet, outermost first.
    pub fn missing_parents(&self, path: &str) -> io::Result<Vec<String>> {
        let mut missing = Vec::new();
        let mut current = path;
        while let Some(folder) = crate::path::parent(current) {
            if self.state_shallow(folder)?.is_some() {
                break;
            }
            missing.push(folder.to_string());
            current = folder;
        }
        missing.reverse();
        Ok(missing)
    }

    /// Metadata of the path itself, or None if nothing is there.
    pub fn state_shallow(&self, path: &str) -> io::Result<Option<Metadata>> {
        match self.parent(path)? {
            Parent::Found(dir, name) => stat(&dir, name),
            _ => Ok(None),
        }
    }

    pub fn state(&self, path: &str) -> io::Result<FileState> {
        match self.parent(path)? {
            Parent::Found(dir, name) => state_in(&dir, name),
            _ => Ok(FileState::Absent),
        }
    }

    pub fn open_file(&self, path: &str) -> io::Result<File> {
        match self.parent(path)? {
            Parent::Found(dir, name) => open_regular(&dir, name),
            _ => Err(ErrorKind::NotFound.into()),
        }
    }

    /// Removes the folder if it is empty, then each parent that became empty.
    pub fn prune(&self, folder: Option<&str>) {
        let mut folder = folder;
        while let Some(path) = folder {
            let Ok(Parent::Found(dir, name)) = self.parent(path) else { return };
            if dir.remove_dir(name).is_err() {
                return;
            }
            folder = crate::path::parent(path);
        }
    }

    /// Whether a file is there under exactly this name.
    pub fn lists(&self, path: &str) -> bool {
        let Ok(Parent::Found(dir, name)) = self.parent(path) else { return false };
        let Ok(mut entries) = dir.entries() else { return false };
        entries.any(|entry| entry.is_ok_and(|entry| entry.file_name() == name))
    }

    pub fn sync_dir(&self, folder: Option<&str>) {
        let dir = match folder {
            None => self.dir.try_clone().ok(),
            Some(path) => match self.parent(path) {
                Ok(Parent::Found(dir, name)) => dir.open_dir_nofollow(name).ok(),
                _ => None,
            },
        };
        if let Some(dir) = dir {
            sync_dir(&dir);
        }
    }
}

pub(crate) fn stat(dir: &Dir, name: &str) -> io::Result<Option<Metadata>> {
    match dir.symlink_metadata(name) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Opens a regular file; never a symlink, and never waits on a pipe.
pub(crate) fn open_regular(dir: &Dir, name: &str) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    cap_std::fs::OpenOptionsExt::custom_flags(
        &mut options,
        rustix::fs::OFlags::NONBLOCK.bits() as i32,
    );
    let file = dir.open_with(name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

pub(crate) fn state_in(dir: &Dir, name: &str) -> io::Result<FileState> {
    let Some(meta) = stat(dir, name)? else { return Ok(FileState::Absent) };
    if meta.is_symlink() {
        return Ok(FileState::Symlink { target: read_link(dir, name)? });
    }
    if meta.is_dir() {
        return Ok(FileState::Directory);
    }
    if !meta.is_file() {
        return Ok(FileState::Special);
    }
    let mut file = open_regular(dir, name)?;
    let executable = is_executable(&file.metadata()?);
    Ok(FileState::File { sha256: hash(&mut file)?, executable })
}

pub(crate) fn read_link(dir: &Dir, name: &str) -> io::Result<String> {
    dir.read_link_contents(name)?
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "a symlink target is not UTF-8"))
}

pub(crate) fn is_executable(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        cap_std::fs::PermissionsExt::mode(&meta.permissions()) & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn hash(reader: &mut impl Read) -> io::Result<String> {
    let mut hashing = Hashing::new(io::sink());
    io::copy(reader, &mut hashing)?;
    Ok(hashing.finish())
}

/// Passes writes on and hashes them.
pub(crate) struct Hashing<W> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Hashing<W> {
    pub fn new(inner: W) -> Self {
        Hashing { inner, hasher: Sha256::new() }
    }

    pub fn finish(self) -> String {
        hex(&self.hasher.finalize())
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hasher.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) fn create_new(dir: &Dir, name: &str) -> io::Result<File> {
    dir.open_with(name, OpenOptions::new().write(true).create_new(true).follow(FollowSymlinks::No))
}

pub(crate) fn make_link(dir: &Dir, target: &str, name: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        dir.symlink_contents(target, name)
    }
    #[cfg(windows)]
    {
        dir.symlink_file(target.replace('/', "\\"), name)
    }
}

/// Makes `path` a link to a folder, or to a file. The target is an absolute path. Only for
/// folders that no task uses yet: on Windows it goes by path, not by handle.
pub(crate) fn link_to(target: &Path, is_dir: bool, root: &Root, path: &str) -> io::Result<()> {
    let Some((dir, name)) = root.make_parent(path)? else {
        return Err(io::Error::new(ErrorKind::AlreadyExists, "a file is where a folder should go"));
    };
    #[cfg(unix)]
    {
        let _ = is_dir;
        dir.symlink_contents(target, name)
    }
    // A symlink needs a special right there; a junction does not.
    #[cfg(windows)]
    {
        if !is_dir {
            return std::os::windows::fs::symlink_file(target, root.path.join(path));
        }
        let _ = (dir, name);
        junction::create(target, root.path.join(path))
    }
}

/// Gives a copied folder the permissions of the original; its owner can always
/// write to it, or it could not be deleted.
#[cfg(unix)]
pub(crate) fn copy_mode(from: &Root, to: &Root, folder: &str) -> io::Result<()> {
    use rustix::fs::{fchmod, fstat, openat, Mode, OFlags};
    // Again by `.`, because on Linux the handles of folders cannot do this.
    let open = |root: &Root| -> io::Result<_> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        if folder.is_empty() {
            return Ok(openat(&root.dir, ".", flags, Mode::empty())?);
        }
        let folder = root.folder(folder)?.ok_or(ErrorKind::NotFound)?;
        Ok(openat(&folder.dir, ".", flags, Mode::empty())?)
    };
    let mode = Mode::from_raw_mode(fstat(open(from)?)?.st_mode) & (Mode::RWXU | Mode::RWXG | Mode::RWXO);
    Ok(fchmod(open(to)?, mode | Mode::RWXU)?)
}

#[cfg(not(unix))]
pub(crate) fn copy_mode(_: &Root, _: &Root, _: &str) -> io::Result<()> {
    Ok(())
}

/// Sets the execute bits the way git does: for everyone who can read.
/// `like` is the file being replaced, whose other permissions are kept.
#[cfg(unix)]
pub(crate) fn set_mode(file: &File, like: Option<&Metadata>, executable: bool) -> io::Result<()> {
    use cap_std::fs::{Permissions, PermissionsExt};
    let mode = match like {
        Some(meta) => meta.permissions().mode(),
        None => file.metadata()?.permissions().mode(),
    } & 0o777;
    let mode = if executable { mode | ((mode & 0o444) >> 2) | 0o100 } else { mode & !0o111 };
    file.set_permissions(Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn set_mode(_: &File, _: Option<&Metadata>, _: bool) -> io::Result<()> {
    Ok(())
}

/// Builds for crash tests stop programs, not the machine, so they skip the
/// slow wait for the disk.
pub(crate) const FLUSH: bool = !cfg!(feature = "failpoints");

pub(crate) fn sync_file(file: &File) -> io::Result<()> {
    if FLUSH { file.sync_all() } else { Ok(()) }
}

/// Waits until everything in a folder, and the way to it from the folder
/// `above`, is on the disk. For files other programs wrote, or many at once.
pub(crate) fn flush_tree(path: &Path, above: &Path) -> io::Result<()> {
    if !FLUSH {
        return Ok(());
    }
    // Flushes the whole file system, in far less time than file by file.
    #[cfg(target_os = "linux")]
    rustix::fs::syncfs(std::fs::File::open(path)?)?;
    #[cfg(not(target_os = "linux"))]
    flush_each(path)?;
    let mut folder = path;
    loop {
        if let Ok(dir) = Dir::open_ambient_dir(folder, ambient_authority()) {
            sync_dir(&dir);
        }
        match folder.parent() {
            Some(parent) if folder != above => folder = parent,
            _ => break,
        }
    }
    // On macOS only this empties the disk's own cache, for all of the above.
    #[cfg(target_vendor = "apple")]
    std::fs::File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn flush_each(folder: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            flush_each(&entry.path())?;
        } else if kind.is_file() {
            #[cfg(unix)]
            rustix::fs::fsync(std::fs::File::open(entry.path())?)?;
            // Windows flushes only files that are open for writing. It refuses
            // that for read-only ones, which git's objects are.
            #[cfg(not(unix))]
            match std::fs::File::options().write(true).open(entry.path()) {
                Ok(file) => file.sync_all()?,
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {}
                Err(e) => return Err(e),
            }
        }
    }
    #[cfg(unix)]
    rustix::fs::fsync(std::fs::File::open(folder)?)?;
    Ok(())
}

pub(crate) fn sync_dir(dir: &Dir) {
    if !FLUSH {
        return;
    }
    // Best effort: Windows and some file systems cannot flush a folder.
    #[cfg(unix)]
    {
        use rustix::fs::{fsync, openat, Mode, OFlags};
        if let Ok(fd) = openat(dir, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()) {
            let _ = fsync(fd);
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(unix)]
fn unsupported(error: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    error == Errno::INVAL || error == Errno::NOSYS || error == Errno::NOTSUP || error == Errno::OPNOTSUPP
}

/// Swaps two paths in one step. `Ok(false)` if the system cannot.
pub(crate) fn exchange(from: &Dir, a: &str, to: &Dir, b: &str) -> io::Result<bool> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        match rustix::fs::renameat_with(from, a, to, b, rustix::fs::RenameFlags::EXCHANGE) {
            Ok(()) => Ok(true),
            Err(e) if unsupported(e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        let _ = (from, a, to, b);
        Ok(false)
    }
}

/// Moves a path, failing with `AlreadyExists` instead of replacing anything.
pub(crate) fn rename_new(from: &Dir, a: &str, to: &Dir, b: &str) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        match rustix::fs::renameat_with(from, a, to, b, rustix::fs::RenameFlags::NOREPLACE) {
            Err(e) if unsupported(e) => {}
            other => return other.map_err(Into::into),
        }
    }
    // Making a hard link also refuses to replace.
    match from.hard_link(a, to, b) {
        Ok(()) => return from.remove_file(a),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    if stat(to, b)?.is_some() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    from.rename(a, to, b)
}

/// What a copy turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Copied {
    File,
    Link,
    /// The source is gone, or is something else now.
    Nothing,
}

/// More do not help: the threads wait for the same file system.
const COPY_THREADS: usize = 4;
/// Files a thread copies before it takes the next ones.
const COPY_BATCH: usize = 32;
/// Larger files gain little from being read ahead.
const READ_AHEAD: u64 = 1 << 20;

/// Copies files and symlinks between folders, several at a time. Says what each
/// became, in the order of `paths`, or which one failed. Fastest if the paths of
/// a folder follow each other.
///
/// `read_ahead` is for copies that are read next: the first read of a copy waits
/// for the disk, even if the original is in memory, and here the waits overlap.
pub(crate) fn copy_all(
    from: &Root,
    paths: &[&str],
    to: &Root,
    read_ahead: bool,
) -> Result<Vec<Copied>, (String, io::Error)> {
    let batches: Vec<&[&str]> = paths.chunks(COPY_BATCH).collect();
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let work = || {
        let mut done = Vec::new();
        while !failed.load(Relaxed) {
            let index = next.fetch_add(1, Relaxed);
            let Some(batch) = batches.get(index) else { break };
            let result = copy_batch(from, batch, to, read_ahead);
            if result.is_err() {
                failed.store(true, Relaxed);
            }
            done.push((index, result));
        }
        done
    };
    let mut done = std::thread::scope(|scope| {
        let threads: Vec<_> = (1..COPY_THREADS.min(batches.len())).map(|_| scope.spawn(work)).collect();
        let mut done = work();
        for thread in threads {
            done.extend(thread.join().expect("copying does not panic"));
        }
        done
    });
    done.sort_by_key(|(index, _)| *index);
    let mut copied = Vec::with_capacity(paths.len());
    for (_, result) in done {
        copied.extend(result?);
    }
    Ok(copied)
}

fn copy_batch(from: &Root, paths: &[&str], to: &Root, read_ahead: bool) -> Result<Vec<Copied>, (String, io::Error)> {
    // The folder of the last file, which most often holds the next one too.
    let mut open: Option<(Option<&str>, Dir, Dir)> = None;
    let mut copied = Vec::with_capacity(paths.len());
    for path in paths {
        let mut copy = || {
            let folder = crate::path::parent(path);
            if open.as_ref().is_none_or(|(last, ..)| *last != folder) {
                let Parent::Found(source, _) = from.parent(path)? else { return Ok(Copied::Nothing) };
                let Some((target, _)) = to.make_parent(path)? else {
                    return Err(io::Error::new(ErrorKind::AlreadyExists, "a file is where a folder should go"));
                };
                open = Some((folder, source, target));
            }
            let (_, source, target) = open.as_ref().expect("opened above");
            let name = folder.map_or(*path, |folder| &path[folder.len() + 1..]);
            if !copy_entry(source, name, target)? {
                return Ok(Copied::Nothing);
            }
            // A file may have become a link, or stopped being one, on the way.
            let Some(meta) = stat(target, name)? else { return Ok(Copied::Nothing) };
            if meta.is_symlink() {
                return Ok(Copied::Link);
            }
            if read_ahead && meta.len() <= READ_AHEAD {
                // Only to have it in memory: whoever needs it reports problems.
                let _ = open_regular(target, name).and_then(|mut file| io::copy(&mut file, &mut io::sink()));
            }
            Ok(Copied::File)
        };
        copied.push(copy().map_err(|error| (path.to_string(), error))?);
    }
    Ok(copied)
}

/// Copies one file or symlink, sharing disk blocks where the system can.
/// `Ok(false)` if the source is gone or is something else now.
fn copy_entry(source_dir: &Dir, name: &str, dir: &Dir) -> io::Result<bool> {
    let Some(meta) = stat(source_dir, name)? else { return Ok(false) };
    if !meta.is_file() && !meta.is_symlink() {
        return Ok(false);
    }
    if meta.is_symlink() {
        make_link(dir, &read_link(source_dir, name)?, name)?;
        return Ok(true);
    }
    let mut source = match open_regular(source_dir, name) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    #[cfg(target_vendor = "apple")]
    if rustix::fs::fclonefileat(&source, dir, name, rustix::fs::CloneFlags::empty()).is_ok() {
        return Ok(true);
    }
    let mut copy = create_new(dir, name)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let cloned = rustix::fs::ioctl_ficlone(&copy, &source).is_ok();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let cloned = false;
    if !cloned {
        io::copy(&mut source, &mut copy)?;
    }
    let meta = source.metadata()?;
    #[cfg(unix)]
    copy.set_permissions(meta.permissions())?;
    // Build tools compare times; a copy that looks new would be rebuilt.
    if let Ok(modified) = meta.modified() {
        let _ = copy.into_std().set_modified(modified.into_std());
    }
    Ok(true)
}

/// Writes a file in a trusted folder so that a crash leaves the old or new version.
pub(crate) fn write_durable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let temp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temp)?;
    file.write_all(bytes)?;
    if FLUSH {
        file.sync_all()?;
    }
    drop(file);
    std::fs::rename(&temp, path)?;
    if let Ok(dir) = Dir::open_ambient_dir(folder, ambient_authority()) {
        sync_dir(&dir);
    }
    Ok(())
}

/// Deletes a folder, also when it holds read-only folders (module caches do).
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let gone = |result: io::Result<()>| match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    };
    match gone(std::fs::remove_dir_all(path)) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            make_writable(path)?;
            gone(std::fs::remove_dir_all(path))
        }
        other => other,
    }
}

fn make_writable(path: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        return Ok(());
    }
    let mut permissions = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.is_dir() {
            permissions.set_mode(permissions.mode() | 0o700);
            std::fs::set_permissions(path, permissions)?;
        }
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(path, permissions)?;
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            make_writable(&entry?.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod copy_tests {
    use super::*;
    use std::fs;

    fn roots(folder: &Path) -> (Root, Root) {
        let [from, to] = ["from", "to"].map(|name| {
            fs::create_dir(folder.join(name)).unwrap();
            Root::open(&folder.join(name)).unwrap()
        });
        (from, to)
    }

    #[test]
    fn copies_many_files_and_says_what_each_became() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = roots(folder.path());
        let mut paths: Vec<String> = (0..500).map(|n| format!("d{}/e{}/f{n}", n % 7, n % 3)).collect();
        for path in &paths {
            let path = from.path.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, path.to_str().unwrap()).unwrap();
        }
        paths.extend(["d1/gone".into(), "gone/too".into(), "d2".into()]);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("e1/f1", from.path.join("d1/link")).unwrap();
            paths.push("d1/link".into());
        }
        paths.sort();
        let copied = copy_all(&from, &paths.iter().map(String::as_str).collect::<Vec<_>>(), &to, true).unwrap();
        assert_eq!(copied.len(), paths.len());
        for (path, copied) in paths.iter().zip(copied) {
            match path.as_str() {
                "d1/gone" | "gone/too" | "d2" => assert_eq!(copied, Copied::Nothing, "{path}"),
                "d1/link" => {
                    assert_eq!(copied, Copied::Link);
                    assert_eq!(fs::read_link(to.path.join(path)).unwrap(), Path::new("e1/f1"));
                }
                _ => {
                    assert_eq!(copied, Copied::File, "{path}");
                    let read = |root: &Root| fs::read(root.path.join(path)).unwrap();
                    assert_eq!(read(&from), read(&to), "{path}");
                }
            }
        }
        assert!(!to.path.join("gone").exists());
    }

    #[test]
    fn names_the_file_that_could_not_be_copied() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = roots(folder.path());
        let paths: Vec<String> = (100..300).map(|n| format!("f{n}")).collect();
        for path in &paths {
            fs::write(from.path.join(path), "new").unwrap();
        }
        fs::write(to.path.join("f250"), "in the way").unwrap();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        assert_eq!(copy_all(&from, &paths, &to, true).unwrap_err().0, "f250");
        assert_eq!(fs::read(to.path.join("f250")).unwrap(), b"in the way");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_copy_through_a_linked_folder() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = roots(folder.path());
        let outside = folder.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("a"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside, from.path.join("d")).unwrap();
        assert_eq!(copy_all(&from, &["d/a"], &to, true).unwrap(), [Copied::Nothing]);
        fs::remove_file(from.path.join("d")).unwrap();
        fs::create_dir(from.path.join("d")).unwrap();
        fs::write(from.path.join("d/a"), "mine").unwrap();
        std::os::unix::fs::symlink(&outside, to.path.join("d")).unwrap();
        assert!(copy_all(&from, &["d/a"], &to, true).is_err());
        assert_eq!(fs::read(outside.join("a")).unwrap(), b"secret");
    }
}
