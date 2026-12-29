//! Links from a task folder to dependency folders of the project.
//!
//! Package managers put links to a project's own packages in `node_modules`:
//! `node_modules/a` leads to `packages/a`. Through one link to the whole folder a
//! task would use the project's version of `a` and test that, not its own work.
//! Such a folder is made in the task instead, with a link for each entry, and
//! those to the project's packages lead to the task's.

use crate::error::Context;
use crate::fsx::{self, Parent, Root};
#[cfg(unix)]
use crate::path::leads_outside;
use crate::path::within;
use crate::{failpoint, Result};
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use std::io::{self, ErrorKind};
use std::path::PathBuf;

/// Where package managers put the commands of packages, as files or links that
/// lead to the packages beside it.
const COMMANDS: &str = ".bin";

struct Linker<'a> {
    project: &'a Root,
    task: &'a Root,
    /// Where to make the links, at the paths they will have in the task folder.
    to: &'a Root,
    /// The folder being linked, and all of them.
    folder: &'a str,
    linked: &'a [String],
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

/// Makes in `to` what the task folder needs at `folder`: a link to the project's,
/// or a folder of links. The task folder has its source files already.
pub(crate) fn link(project: &Root, task: &Root, to: &Root, folder: &str, linked: &[String]) -> Result<()> {
    let linker = Linker { project, task, to, folder, linked };
    let what = || format!("link {folder}");
    let entries = linker.entries(folder).context(what)?;
    let mut own = false;
    for entry in &entries {
        own = own || linker.own_package(entry).context(what)?.is_some();
        if !own && linker.is_scope(entry) {
            for entry in linker.entries(&entry.path).context(what)? {
                own = own || linker.own_package(&entry).context(what)?.is_some();
            }
        }
    }
    if own {
        return linker.fill(folder, entries);
    }
    fsx::link_to(&project.path.join(folder), true, to, folder).context(what)?;
    failpoint::hit()
}

impl Linker<'_> {
    fn fill(&self, folder: &str, entries: Vec<Entry>) -> Result<()> {
        for entry in entries {
            let path = &entry.path;
            if self.is_scope(&entry) || (folder == self.folder && self.name(path) == COMMANDS && matches!(entry.kind, Kind::Folder)) {
                let inner = self.entries(path).context(|| format!("read {path}"))?;
                self.fill(path, inner)?;
                continue;
            }
            self.entry(&entry).context(|| format!("link {path}"))?;
            failpoint::hit()?;
        }
        Ok(())
    }

    fn entry(&self, entry: &Entry) -> io::Result<()> {
        let path = &entry.path;
        match entry.kind {
            Kind::Folder => fsx::link_to(&self.project.path.join(path), true, self.to, path),
            // Few and small: notes of the package manager, and commands, which
            // find their package by the folder they are in.
            Kind::File => match fsx::copy_all(self.project, &[path], self.to, false) {
                Ok(_) => Ok(()),
                Err((_, error)) => Err(error),
            },
            Kind::Link => {
                #[cfg(unix)]
                if let Some((dir, name)) = self.open(path)? {
                    let target = fsx::read_link(&dir, name)?;
                    let inside = &path[self.folder.len() + 1..];
                    if !leads_outside(inside, &target) {
                        let Some((dir, name)) = self.to.make_parent(path)? else {
                            return Err(ErrorKind::AlreadyExists.into());
                        };
                        return fsx::make_link(&dir, &target, name);
                    }
                }
                let target = match self.own_package(entry)? {
                    Some(own) => self.task.path.join(own),
                    None => match self.leads_to(path)? {
                        Some(target) => target,
                        // Leads nowhere in the project either.
                        None => return Ok(()),
                    },
                };
                let is_dir = target.is_dir();
                fsx::link_to(&target, is_dir, self.to, path)
            }
        }
    }

    /// What the task has its own copy of, if the entry is a link to that.
    fn own_package(&self, entry: &Entry) -> io::Result<Option<String>> {
        if !matches!(entry.kind, Kind::Link) {
            return Ok(None);
        }
        let Some(target) = self.leads_to(&entry.path)? else { return Ok(None) };
        let Ok(inside) = target.strip_prefix(&self.project.path) else { return Ok(None) };
        let names: Option<Vec<&str>> = inside.iter().map(|name| name.to_str()).collect();
        let Some(path) = names.map(|names| names.join("/")).filter(|path| !path.is_empty()) else { return Ok(None) };
        if self.linked.iter().any(|folder| within(folder, &path)) || self.task.state_shallow(&path)?.is_none() {
            return Ok(None);
        }
        Ok(Some(path))
    }

    /// Where a link of the project ends. None if nowhere.
    fn leads_to(&self, path: &str) -> io::Result<Option<PathBuf>> {
        match fsx::canonical(&self.project.path.join(path)) {
            Ok(target) => Ok(Some(target)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `@scope`, a folder of packages.
    fn is_scope(&self, entry: &Entry) -> bool {
        matches!(entry.kind, Kind::Folder)
            && self.name(&entry.path).starts_with('@')
            && entry.path.len() == self.folder.len() + 1 + self.name(&entry.path).len()
    }

    fn name<'p>(&self, path: &'p str) -> &'p str {
        path.rsplit('/').next().unwrap_or(path)
    }

    fn open<'p>(&self, path: &'p str) -> io::Result<Option<(Dir, &'p str)>> {
        match self.project.parent(path)? {
            Parent::Found(dir, name) => Ok(Some((dir, name))),
            _ => Ok(None),
        }
    }

    fn entries(&self, folder: &str) -> io::Result<Vec<Entry>> {
        let Some((dir, name)) = self.open(folder)? else { return Ok(Vec::new()) };
        let mut found = Vec::new();
        for entry in dir.open_dir_nofollow(name)?.entries()? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(io::Error::new(ErrorKind::InvalidData, format!("a name in {folder} is not UTF-8")));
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
            found.push(Entry { path: format!("{folder}/{name}"), kind });
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }
}
