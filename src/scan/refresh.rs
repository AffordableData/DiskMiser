//! Build changes off the UI thread, then replace only affected nodes. A batch
//! is valid only for the exact Tree it was prepared against.
use super::*;
use std::collections::{HashMap, HashSet};

struct Entry {
    parent: Id,
    previous: Option<Id>,
    node: Option<Node>,
    subtree: Option<Tree>,
}
struct Snapshot {
    id: Id,
    git: bool,
    linked: bool,
    skipped: u64,
    links: u64,
    errors: Vec<String>,
    stamp: (u64, u32),
}
#[derive(Default)]
pub struct Patch {
    edits: Vec<Entry>,
    listings: Vec<Snapshot>,
    space: Option<(u64, u64)>,
    pub paths: Vec<PathBuf>,
}

impl Tree {
    /// Enumerate each affected parent at most once. New directories are
    /// indexed recursively, unchanged siblings retain their IDs and data.
    pub fn prepare(&self, paths: &[PathBuf], manual: bool, ctl: &Control) -> Result<Patch, String> {
        let mut patch = Patch::default();
        let mut parents = HashSet::new();
        let mut force = HashSet::new();
        for p in paths {
            if !p.starts_with(&self.root) {
                continue;
            }
            if p == &self.root {
                parents.insert(0);
                continue;
            }
            if let Some(id) = self.locate(p)
                && self.node(id).is_dir()
            {
                if manual {
                    force.insert(id);
                } else {
                    parents.insert(id);
                }
            }
            for up in p.ancestors().skip(1) {
                if let Some(id) = self.locate(up)
                    && self.node(id).is_dir()
                {
                    parents.insert(id);
                    break;
                }
            }
        }
        let options = ScanOptions::default();
        let scope = Scope {
            root: &self.root,
            options: &options,
            #[cfg(unix)]
            device: 0,
        };
        let now = now();
        let mut parents: Vec<Id> = parents.into_iter().collect();
        parents.sort_by_cached_key(|id| self.ancestors(*id).len());
        let mut removed = HashSet::new();
        for id in parents {
            if ctl.cancelled() {
                return Err("Refresh canceled".into());
            }
            if self.ancestors(id).iter().any(|v| removed.contains(v)) {
                continue;
            }
            let path = self.path(id);
            let meta = match fs::symlink_metadata(&path) {
                Ok(m)
                    if !link(&m)
                        && m.is_dir()
                        && dunce::canonicalize(&path).ok().as_ref() == Some(&path) =>
                {
                    m
                }
                _ if id != 0 => continue,
                _ => {
                    return Err("Scan root unavailable. Check the drive or choose a folder.".into());
                }
            };
            let grouped = path.iter().any(|part| named(part, ".git"))
                || self
                    .ancestors(id)
                    .iter()
                    .any(|&a| matches!(self.node(a).hint, Hint::Build | Hint::Cache));
            let job = Job {
                id,
                downloads: path.iter().any(|s| named(s, "Downloads")),
                path,
                grouped,
                top: 0,
                weight: 0.,
            };
            let listing = read(&job, now, ctl, &scope);
            if listing.skipped != 0 {
                return Err(format!(
                    "Refresh incomplete. {}",
                    listing
                        .errors
                        .first()
                        .map_or("Rescan to retry.", String::as_str)
                ));
            }
            let mut old: HashMap<&OsStr, Id> = self
                .children(id)
                .iter()
                .map(|&i| (self.node(i).name.as_ref(), i))
                .collect();
            for node in listing.nodes {
                let previous = old.remove(node.name.as_ref());
                if let Some(prev) = previous {
                    let before = self.node(prev);
                    if !force.contains(&prev)
                        && before.is_dir() == node.is_dir()
                        && (node.is_dir()
                            || (node.size, node.modified, node.modified_nanos)
                                == (before.size, before.modified, before.modified_nanos))
                    {
                        continue;
                    }
                    removed.insert(prev);
                }
                let child = job.path.join(&*node.name);
                let subtree = if node.is_dir() {
                    let mut sub = scan(&child, ctl)?;
                    if sub.root != child {
                        return Err("Folder changed while refreshing. Rescan to retry.".into());
                    }
                    if grouped || matches!(node.hint, Hint::Build | Hint::Cache) {
                        for n in &mut sub.nodes {
                            if n.hint != Hint::Worktree {
                                n.hint = Hint::None;
                            }
                        }
                    }
                    Some(sub)
                } else {
                    None
                };
                patch.paths.push(child);
                patch.edits.push(Entry {
                    parent: id,
                    previous,
                    node: Some(node),
                    subtree,
                });
            }
            for (_, prev) in old {
                patch.paths.push(self.path(prev));
                removed.insert(prev);
                patch.edits.push(Entry {
                    parent: id,
                    previous: Some(prev),
                    node: None,
                    subtree: None,
                });
            }
            patch.listings.push(Snapshot {
                id,
                git: listing.git,
                linked: listing.linked,
                skipped: listing.skipped,
                links: listing.links,
                errors: listing.errors,
                stamp: (modified(&meta), subsec(&meta)),
            });
        }
        patch.space = fs2::available_space(&self.root)
            .ok()
            .zip(fs2::total_space(&self.root).ok());
        Ok(patch)
    }
    fn release_branch(&mut self, id: Id) {
        let mut stack = vec![id];
        while let Some(child) = stack.pop() {
            let node = &mut self.nodes[child as usize];
            node.parent = FILE;
            node.name = OsString::new().into_boxed_os_str();
            self.free_nodes.push(child);
            if node.is_dir() {
                let folder = std::mem::take(&mut self.folders[node.dir as usize]);
                self.links = self.links.saturating_sub(folder.direct_links);
                self.skipped = self.skipped.saturating_sub(folder.direct_skipped);
                self.free_dirs.push(node.dir);
                stack.extend(folder.ids);
            }
        }
    }
    fn add_node(&mut self, mut node: Node, mut folder: Option<Folder>) -> Id {
        let parent = self.node(node.parent).dir as usize;
        if let Some(ref mut d) = folder {
            d.ids.clear();
            let f = std::mem::take(d);
            node.dir = if let Some(key) = self.free_dirs.pop() {
                self.folders[key as usize] = f;
                key
            } else {
                self.folders.push(f);
                (self.folders.len() - 1) as Id
            };
        }
        let id = if let Some(slot) = self.free_nodes.pop() {
            self.nodes[slot as usize] = node;
            slot
        } else {
            self.nodes.push(node);
            (self.nodes.len() - 1) as Id
        };
        self.folders[parent].ids.push(id);
        self.index_one(id);
        id
    }
    fn index_one(&mut self, id: Id) {
        if self.node(id).hint == Hint::Worktree {
            self.worktrees.push(id)
        }
        if id != 0 && self.node(id).size > 0 && self.node(id).hint != Hint::None {
            self.candidates.push(id)
        }
    }
    fn insert_tree(&mut self, mut sub: Tree, parent: Id, original: Hint) {
        self.links += sub.links;
        self.skipped += sub.skipped;
        self.errors.extend(
            sub.errors
                .into_iter()
                .take(24usize.saturating_sub(self.errors.len())),
        );
        let mut remap = Vec::with_capacity(sub.nodes.len());
        for (i, mut entry) in sub.nodes.into_iter().enumerate() {
            entry.parent = if i == 0 {
                parent
            } else {
                remap[entry.parent as usize]
            };
            if i == 0 && entry.hint != Hint::Worktree {
                entry.hint = original
            }
            let f = entry
                .is_dir()
                .then(|| std::mem::take(&mut sub.folders[entry.dir as usize]));
            remap.push(self.add_node(entry, f));
        }
        for id in remap {
            self.sort_folder(id)
        }
    }
    fn sort_folder(&mut self, id: Id) {
        let d = self.node(id).dir;
        if let Some(folder) = self.folders.get_mut(d as usize) {
            folder
                .ids
                .sort_unstable_by_key(|&key| std::cmp::Reverse(self.nodes[key as usize].size));
        }
    }
    pub fn apply(&mut self, patch: Patch) {
        let mut dirty = HashSet::new();
        for list in patch.listings {
            dirty.extend(self.ancestors(list.id));
            let dir = self.node(list.id).dir as usize;
            let f = &mut self.folders[dir];
            self.skipped = self.skipped.saturating_sub(f.direct_skipped) + list.skipped;
            self.links = self.links.saturating_sub(f.direct_links) + list.links;
            self.errors.extend(
                list.errors
                    .into_iter()
                    .take(24usize.saturating_sub(self.errors.len())),
            );
            f.direct_git = list.git;
            f.direct_links = list.links;
            f.direct_skipped = list.skipped;
            let node = &mut self.nodes[list.id as usize];
            (node.modified, node.modified_nanos) = list.stamp;
            if list.linked {
                node.hint = Hint::Worktree
            } else if node.hint == Hint::Worktree {
                node.hint = Hint::None
            }
        }
        for prev in patch.edits.iter().filter_map(|e| e.previous) {
            self.release_branch(prev)
        }
        self.candidates
            .retain(|i| self.nodes[*i as usize].parent != FILE && !dirty.contains(i));
        self.worktrees
            .retain(|i| self.nodes[*i as usize].parent != FILE && !dirty.contains(i));
        for &id in &dirty {
            let dir = self.node(id).dir as usize;
            self.folders[dir]
                .ids
                .retain(|i| self.nodes[*i as usize].parent != FILE);
        }
        for change in patch.edits {
            if let Some(n) = change.node {
                if let Some(t) = change.subtree {
                    self.insert_tree(t, change.parent, n.hint)
                } else {
                    self.add_node(n, None);
                }
            }
        }
        let mut dirty: Vec<_> = dirty.into_iter().collect();
        dirty.sort_by_cached_key(|&id| std::cmp::Reverse(self.ancestors(id).len()));
        for id in dirty {
            let dir = self.node(id).dir as usize;
            let f = &self.folders[dir];
            let (mut files, mut dirs, mut size) = (0, 0, 0u64);
            let (mut git, mut incomplete) = (f.direct_git, f.direct_skipped != 0);
            for &child in &f.ids {
                let (cf, cd) = self.counts(child);
                files += cf;
                dirs += cd + u64::from(self.node(child).is_dir());
                size = size.saturating_add(self.node(child).size);
                git |= self.has_git(child);
                incomplete |= self.incomplete(child);
            }
            let f = &mut self.folders[dir];
            f.files = files;
            f.dirs = dirs;
            f.git = git;
            f.incomplete = incomplete;
            self.nodes[id as usize].size = size;
            self.sort_folder(id);
            self.index_one(id);
        }
        let key = |i: &Id| std::cmp::Reverse(self.nodes[*i as usize].size);
        self.candidates.sort_unstable_by_key(key);
        self.worktrees.sort_unstable_by_key(key);
        self.space = patch.space;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compare(t: &mut Tree, paths: &[PathBuf], force: bool) {
        let patch = t.prepare(paths, force, &Control::default()).unwrap();
        t.apply(patch);
        let fresh = scan(&t.root, &Control::default()).unwrap();
        assert_eq!(t.iter().count(), fresh.iter().count());
        assert_eq!(t.worktrees.len(), fresh.worktrees.len());
        assert_eq!(t.candidates.len(), fresh.candidates.len());
        for (id, n) in fresh.iter() {
            let ours = t.locate(&fresh.path(id)).unwrap();
            assert_eq!(t.node(ours).size, n.size);
            assert_eq!(t.node(ours).hint, n.hint);
            assert_eq!(t.counts(ours), fresh.counts(id));
            assert_eq!(t.has_git(ours), fresh.has_git(id));
            assert!(
                t.children(ours)
                    .windows(2)
                    .all(|w| t.node(w[0]).size >= t.node(w[1]).size)
            );
        }
    }
    #[test]
    fn incremental_updates_match_full_walk() {
        let temp = tempfile::tempdir().unwrap();
        let mut tree = scan(temp.path(), &Control::default()).unwrap();
        let old = tree.root.join("example");
        let moved = tree.root.join("other");
        fs::create_dir_all(old.join("target/demo")).unwrap();
        fs::write(old.join("target/demo/file"), "a").unwrap();
        fs::write(old.join(".git"), "gitdir").unwrap();
        compare(&mut tree, std::slice::from_ref(&old), false);
        let file = old.join("target/demo/file");
        fs::write(&file, "much longer").unwrap();
        compare(&mut tree, std::slice::from_ref(&file), false);
        fs::remove_file(old.join(".git")).unwrap();
        compare(&mut tree, &[old.join(".git")], false);
        fs::rename(&old, &moved).unwrap();
        compare(&mut tree, &[old, moved.clone()], false);
        fs::write(moved.join("target/demo/file"), "force refresh").unwrap();
        compare(&mut tree, std::slice::from_ref(&moved), true);
        fs::remove_dir_all(&moved).unwrap();
        compare(&mut tree, &[moved], false);
        assert!(tree.search("example").is_empty());
    }
}
