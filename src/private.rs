//! Replaces links to the project's folders with copies of the task's own.
//!
//! Only folders of the project are copied, never what a link in the task folder
//! leads to: the task may have changed it. What is linked and what is a copy is
//! read from the disk, so an interrupted operation can just be repeated.

use crate::error::Context;
use crate::fsx::{self, Copied, Parent, Root};
use crate::path::{parent, within, STAGE_DIR};
use crate::{failpoint, links, Error, Result};
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

/// Where links and copies are prepared, in the staging folder. A space keeps it apart from
/// the ids of changesets.
const PRIVATE: &str = "linked folders";
const NEW: &str = "new";
/// Links on their way out, by path, to put back if the copy did not arrive.
const OLD: &str = "old";

/// Makes `folders`, which are among the `linked` ones, the task's own.
pub(crate) fn make(project: &Root, task: &Root, folders: &[&String], linked: &[String]) -> Result<()> {
    let mut links = Vec::new();
    for folder in folders {
        links.extend(links_to_project(project, task, folder).context(|| format!("read {folder}"))?);
    }
    let copier = Copier { project, task, linked };
    bring(task, &links, |path, new| copier.copy(path, new))
}

/// Links `folders`, at whose paths the task has nothing yet.
pub(crate) fn link(project: &Root, task: &Root, folders: &[String], linked: &[String]) -> Result<()> {
    bring(task, folders, |path, new| links::link(project, task, new, path, linked))
}

/// Prepares what belongs at `paths` in a staging folder, then moves it there, so
/// that an interruption leaves nothing half made.
fn bring(task: &Root, paths: &[String], prepare: impl Fn(&str, &Root) -> Result<()>) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let what = || "prepare linked folders".to_string();
    let stage = task.make_folder(&format!("{STAGE_DIR}/{PRIVATE}")).context(what)?;
    let new = stage.make_folder(NEW).context(what)?;
    for path in paths {
        prepare(path, &new)?;
        failpoint::hit()?;
    }
    fsx::flush_tree(&new.path, &task.path).context(|| "flush linked folders".into())?;
    failpoint::hit()?;
    for path in paths {
        let what = || format!("put {path} in place");
        // There is none to replace if the task deleted it, or is to get one.
        if task.state_shallow(path).context(what)?.is_some() {
            move_new(task, path, &stage, &format!("{OLD}/{path}")).context(what)?;
        }
        failpoint::hit()?;
        move_new(&new, path, task, path).context(what)?;
        failpoint::hit()?;
        task.sync_dir(parent(path));
    }
    // Windows does not delete folders that are open.
    drop((stage, new));
    settle(task)
}

/// Puts back links whose copy did not arrive, and removes the staging folder.
pub(crate) fn settle(task: &Root) -> Result<()> {
    let what = || "clean up linked folders".to_string();
    let Ok(top) = task.dir().open_dir_nofollow(STAGE_DIR) else { return Ok(()) };
    if fsx::stat(&top, PRIVATE).context(what)?.is_none() {
        drop(top);
        // Only if it is empty, which an interruption can leave.
        let _ = task.dir().remove_dir(STAGE_DIR);
        return Ok(());
    }
    if let Some(old) = task.folder(&format!("{STAGE_DIR}/{PRIVATE}/{OLD}")).context(what)? {
        let mut found = Vec::new();
        list(&old, "", &mut |entry, _| {
            if matches!(entry.kind, Kind::Link) {
                found.push(entry.path);
            }
            Ok(())
        })
        .context(what)?;
        for path in found {
            if task.state_shallow(&path).context(what)?.is_none() {
                move_new(&old, &path, task, &path).context(what)?;
                task.sync_dir(parent(&path));
                failpoint::hit()?;
            }
        }
    }
    // Not through a link the task may have put there.
    let result = match fsx::stat(&top, PRIVATE).context(what)? {
        Some(meta) if meta.is_dir() => top.remove_dir_all(PRIVATE),
        Some(_) => top.remove_file(PRIVATE).or_else(|_| top.remove_dir(PRIVATE)),
        None => Ok(()),
    };
    result.context(what)?;
    failpoint::hit()?;
    drop(top);
    let _ = task.dir().remove_dir(STAGE_DIR);
    Ok(())
}

fn move_new(from: &Root, a: &str, to: &Root, b: &str) -> io::Result<()> {
    let Parent::Found(source, a) = from.parent(a)? else { return Err(ErrorKind::NotFound.into()) };
    let Some((target, b)) = to.make_parent(b)? else { return Err(ErrorKind::AlreadyExists.into()) };
    if fsx::stat(&target, b)?.is_some() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    source.rename(a, &target, b)
}

/// The links in or at `folder` that lead to the same place in the project: one,
/// or one for each entry; see [`crate::links`]. The folder itself if the task
/// has nothing there.
fn links_to_project(project: &Root, task: &Root, folder: &str) -> io::Result<Vec<String>> {
    let ours = |path: &str| -> io::Result<bool> {
        if !project.state_shallow(path)?.is_some_and(|meta| meta.is_dir()) {
            return Ok(false);
        }
        let real = |root: &Root| fsx::canonical(&root.path.join(path)).ok();
        Ok(real(task).is_some_and(|target| Some(target) == real(project)))
    };
    let Some(meta) = task.state_shallow(folder)? else {
        let exists = project.state_shallow(folder)?.is_some_and(|meta| meta.is_dir());
        return Ok(if exists { vec![folder.to_string()] } else { Vec::new() });
    };
    if meta.is_symlink() {
        return Ok(if ours(folder)? { vec![folder.to_string()] } else { Vec::new() });
    }
    let mut found = Vec::new();
    if meta.is_dir() {
        let mut folders = vec![folder.to_string()];
        while let Some(current) = folders.pop() {
            let Some(root) = task.folder(&current)? else { continue };
            for entry in entries(root.dir(), "")? {
                let path = format!("{current}/{}", entry.path);
                match entry.kind {
                    Kind::Link if ours(&path)? => found.push(path),
                    Kind::Folder if current == folder && entry.path.starts_with('@') => folders.push(path),
                    _ => {}
                }
            }
        }
    }
    Ok(found)
}

enum Kind {
    Folder,
    File,
    Link,
}

struct Entry {
    path: String,
    kind: Kind,
}

fn entries(dir: &Dir, folder: &str) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    for entry in dir.entries()? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(io::Error::new(ErrorKind::InvalidData, format!("a name in {folder:?} is not UTF-8")));
        };
        let kind = if kind.is_symlink() {
            Kind::Link
        } else if kind.is_dir() {
            Kind::Folder
        } else if kind.is_file() {
            Kind::File
        } else {
            continue;
        };
        found.push(Entry { path: if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }, kind });
    }
    Ok(found)
}

/// Everything below `folder`, a folder before what is in it.
fn list(root: &Root, folder: &str, found: &mut impl FnMut(Entry, &Dir) -> io::Result<()>) -> io::Result<()> {
    let mut folders = vec![(root.dir().try_clone()?, folder.to_string())];
    while let Some((dir, folder)) = folders.pop() {
        for entry in entries(&dir, &folder)? {
            if matches!(entry.kind, Kind::Folder) {
                let name = entry.path.rsplit('/').next().unwrap_or_default();
                folders.push((dir.open_dir_nofollow(name)?, entry.path.clone()));
            }
            found(entry, &dir)?;
        }
    }
    Ok(())
}

struct Copier<'a> {
    project: &'a Root,
    task: &'a Root,
    linked: &'a [String],
}

impl Copier<'_> {
    /// Copies the project's folder `path` to the same path in `new`.
    fn copy(&self, path: &str, new: &Root) -> Result<()> {
        let what = || format!("copy {path}");
        let from = self.project.folder(path).context(what)?.ok_or(Error::Busy)?;
        let to = new.make_folder(path).context(what)?;
        let (mut files, mut links, mut folders) = (Vec::new(), Vec::new(), vec![String::new()]);
        list(&from, "", &mut |entry, dir| {
            match entry.kind {
                Kind::Folder => folders.push(entry.path),
                Kind::File => files.push(entry.path),
                Kind::Link => {
                    let name = entry.path.rsplit('/').next().unwrap_or_default();
                    links.push((fsx::read_link(dir, name)?, entry.path));
                }
            }
            Ok(())
        })
        .context(what)?;
        for folder in folders.iter().filter(|folder| !folder.is_empty()) {
            to.make_folder(folder).context(what)?;
        }
        let paths: Vec<&str> = files.iter().map(String::as_str).collect();
        let copied = fsx::copy_all(&from, &paths, &to, false)
            .map_err(|(file, source)| Error::Io { context: format!("copy {path}/{file}"), source })?;
        // An install is running in the project.
        if copied.iter().any(|copied| *copied != Copied::File) {
            return Err(Error::Busy);
        }
        for (target, link) in &links {
            self.link(target, &format!("{path}/{link}"), &to, link).context(|| format!("copy {path}/{link}"))?;
        }
        for folder in &folders {
            fsx::copy_mode(&from, &to, folder).context(what)?;
        }
        Ok(())
    }

    /// Makes `path`, a link in the project, again as `name` in `to`. It leads to
    /// the task's version of its target, if there is one, or to the same place.
    fn link(&self, target: &str, path: &str, to: &Root, name: &str) -> io::Result<()> {
        let folder = self.project.path.join(parent(path).unwrap_or_default());
        let mut real = plain(&folder.join(target.strip_prefix(r"\\?\").unwrap_or(target)));
        if !real.starts_with(&self.project.path) {
            // It may name the project's folder in another way, such as by a short
            // name of Windows or through a link.
            real = fsx::canonical(&real).ok().filter(|end| end.starts_with(&self.project.path)).unwrap_or(real);
        }
        let mut leads_to = real.clone();
        if let Ok(inside) = real.strip_prefix(&self.project.path) {
            let names: Option<Vec<&str>> = inside.iter().map(|name| name.to_str()).collect();
            let inside = names.unwrap_or_default().join("/");
            let own = inside.is_empty()
                || self.linked.iter().any(|folder| within(folder, &inside))
                || self.task.state_shallow(&inside)?.is_some();
            if own {
                if cfg!(unix) && !Path::new(target).is_absolute() {
                    let Some((dir, name)) = to.make_parent(name)? else { return Err(ErrorKind::AlreadyExists.into()) };
                    return fsx::make_link(&dir, target, name);
                }
                leads_to = self.task.path.join(inside);
            }
        }
        // Windows needs to know which kind of link to make.
        if cfg!(windows) && !real.exists() {
            return Ok(());
        }
        fsx::link_to(&leads_to, real.is_dir(), to, name)
    }
}

/// Without `.` and `..`, which only lead through real folders here.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}
