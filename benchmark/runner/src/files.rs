use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum File {
    Bytes(Vec<u8>),
    Executable(Vec<u8>),
    Link(String),
}

pub type Tree = BTreeMap<String, File>;

/// Every file in a folder, except the library's and git's own.
pub fn read(root: &Path) -> Tree {
    fn walk(root: &Path, folder: &Path, tree: &mut Tree) {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap().to_str().expect("a UTF-8 name").replace('\\', "/");
            let kind = entry.file_type().unwrap();
            if name == ".agent-changeset" || name == ".git" {
                continue;
            } else if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                tree.insert(name, File::Link(target.to_str().expect("a UTF-8 target").into()));
            } else if kind.is_dir() {
                walk(root, &path, tree);
            } else {
                let bytes = fs::read(&path).unwrap();
                #[cfg(unix)]
                let executable = std::os::unix::fs::PermissionsExt::mode(&entry.metadata().unwrap().permissions()) & 0o100 != 0;
                #[cfg(not(unix))]
                let executable = false;
                tree.insert(name, if executable { File::Executable(bytes) } else { File::Bytes(bytes) });
            }
        }
    }
    let mut tree = Tree::new();
    if root.exists() {
        walk(root, root, &mut tree);
    }
    tree
}

/// Makes a folder hold exactly these files. For folders of our own only.
pub fn write(root: &Path, tree: &Tree) {
    fs::create_dir_all(root).unwrap();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if matches!(entry.file_name().to_str(), Some(".git" | ".agent-changeset")) {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            fs::remove_dir_all(entry.path()).unwrap();
        } else {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    for (name, file) in tree {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match file {
            File::Bytes(bytes) => fs::write(path, bytes).unwrap(),
            File::Executable(bytes) => {
                fs::write(&path, bytes).unwrap();
                #[cfg(unix)]
                fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            }
            #[cfg(unix)]
            File::Link(target) => std::os::unix::fs::symlink(target, path).unwrap(),
            #[cfg(not(unix))]
            File::Link(target) => panic!("cannot make a link to {target} here"),
        }
    }
}
