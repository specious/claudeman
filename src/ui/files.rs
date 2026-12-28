//! What the size pass learns of the disk: how much each folder takes, and every
//! name under the roots for the files filter.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::paths::Root;
use crate::util;

/// Every file and folder under the roots, each named by its place under its
/// root. A machine can easily hold fifty thousand, so the names are kept end to
/// end in one string.
#[derive(Default)]
pub struct Index {
    roots: Vec<Base>,
    text: String,
    entries: Vec<Entry>,
}

struct Base {
    path: PathBuf,
    /// What leads the names under it: nothing for the configuration directory.
    prefix: String,
}

struct Entry {
    start: u32,
    len: u32,
    root: u16,
    /// The root itself, whose name is its whole path.
    top: bool,
}

impl Index {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn name(&self, at: usize) -> &str {
        let e = &self.entries[at];
        &self.text[e.start as usize..(e.start + e.len) as usize]
    }

    pub fn path(&self, at: usize) -> PathBuf {
        let e = &self.entries[at];
        let root = &self.roots[e.root as usize];
        if e.top { root.path.clone() } else { root.path.join(&self.name(at)[root.prefix.len()..]) }
    }

    fn push(&mut self, root: usize, name: &str, top: bool) {
        let start = self.text.len() as u32;
        self.text.push_str(name);
        self.entries.push(Entry { start, len: name.len() as u32, root: root as u16, top });
    }
}

#[derive(Default)]
pub struct Measured {
    /// Disk use of every folder, of each root, and of the files directly in one.
    pub sizes: HashMap<PathBuf, u64>,
    pub index: Index,
}

/// One folder and what is in it.
struct Folder {
    name: String,
    size: u64,
    files: Vec<(String, u64)>,
    folders: Vec<Folder>,
}

/// Read a folder, its subfolders on whichever cores are free. `skip` holds the
/// other roots, which are walked for themselves.
fn walk(path: &Path, name: String, own: u64, skip: &[(PathBuf, u64)]) -> Folder {
    let mut folder = Folder { name, size: own, files: Vec::new(), folders: Vec::new() };
    let mut within = Vec::new();
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        // Does not follow a symbolic link.
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let size = util::allocated(&meta);
        if meta.is_dir() {
            let path = entry.path();
            match skip.iter().find(|(root, _)| *root == path) {
                Some((_, total)) => folder.size += total,
                None => within.push((path, name, size)),
            }
        } else {
            folder.size += size;
            folder.files.push((name, size));
        }
    }
    folder.folders = within.into_par_iter().map(|(path, name, size)| walk(&path, name, size, skip)).collect();
    folder.size += folder.folders.iter().map(|f| f.size).sum::<u64>();
    folder
}

/// Put a folder's names in the index, `lead` being the folder's own name and a
/// slash, or a root's label.
fn file_away(out: &mut Measured, root: usize, path: &Path, lead: &mut String, folder: Folder, top: bool) {
    let length = lead.len();
    for (name, size) in folder.files {
        if top {
            out.sizes.insert(path.join(&name), size);
        }
        lead.push_str(&name);
        out.index.push(root, lead, false);
        lead.truncate(length);
    }
    for child in folder.folders {
        let path = path.join(&child.name);
        lead.push_str(&child.name);
        out.index.push(root, lead, false);
        out.sizes.insert(path.clone(), child.size);
        lead.push('/');
        file_away(out, root, &path, lead, child, false);
        lead.truncate(length);
    }
}

pub fn measure(roots: &[Root], home: &Path) -> Measured {
    let mut out = Measured::default();
    // The deepest first: a root inside another is named for itself, and only its
    // total is wanted by the one around it.
    let mut ordered: Vec<&Root> = roots.iter().collect();
    ordered.sort_by_key(|r| std::cmp::Reverse(r.path.components().count()));
    let mut done: Vec<(PathBuf, u64)> = Vec::new();
    for root in ordered {
        let Ok(meta) = fs::symlink_metadata(&root.path) else { continue };
        let at = out.index.roots.len();
        let mut prefix = if root.label == "config" { String::new() } else { format!("{}: ", root.label) };
        out.index.roots.push(Base { path: root.path.clone(), prefix: prefix.clone() });
        out.index.push(at, &util::tilde(&root.path, home), true);
        let own = util::allocated(&meta);
        let total = if meta.is_dir() {
            let folder = walk(&root.path, String::new(), own, &done);
            let total = folder.size;
            file_away(&mut out, at, &root.path, &mut prefix, folder, true);
            total
        } else {
            own
        };
        out.sizes.insert(root.path.clone(), total);
        done.push((root.path.clone(), total));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_each_entry_once_and_adds_up_the_folders() {
        let base = std::env::temp_dir().join(format!("cm-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("outer/a/b")).unwrap();
        fs::create_dir_all(base.join("outer/inner")).unwrap();
        fs::write(base.join("outer/a/b/deep.txt"), "x".repeat(5000)).unwrap();
        fs::write(base.join("outer/inner/mine.txt"), "y".repeat(5000)).unwrap();
        fs::write(base.join("outer/top.json"), "{}").unwrap();
        let root = |label: &'static str, path: PathBuf| Root { label, path, about: "" };
        let roots = [root("config", base.join("outer")), root("scratch", base.join("outer").join("inner"))];
        let measured = measure(&roots, &base);
        let index = &measured.index;
        let mut names: Vec<&str> = (0..index.len()).map(|i| index.name(i)).collect();
        names.sort_unstable();
        let separator = std::path::MAIN_SEPARATOR;
        let mut expected = vec![
            format!("~{separator}outer"),
            format!("~{separator}outer{separator}inner"),
            "a".into(),
            "a/b".into(),
            "a/b/deep.txt".into(),
            "scratch: mine.txt".into(),
            "top.json".into(),
        ];
        expected.sort();
        assert_eq!(names, expected);
        for i in 0..index.len() {
            assert!(index.path(i).exists(), "{}", index.name(i));
        }
        let size = |path: &str| measured.sizes.get(&base.join(path)).copied();
        assert_eq!(size("outer"), Some(util::disk_usage(&base.join("outer"))));
        assert_eq!(size("outer/a"), Some(util::disk_usage(&base.join("outer/a"))));
        // Files are looked up as they are shown, but for those directly in a root.
        assert!(size("outer/top.json").is_some());
        assert_eq!(size("outer/a/b/deep.txt"), None);
        fs::remove_dir_all(base).unwrap();
    }
}
