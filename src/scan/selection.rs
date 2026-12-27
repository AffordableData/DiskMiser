use super::*;

impl Tree {
    pub(crate) fn direct_git(&self, id: Id) -> bool {
        self.folder(id).is_some_and(|f| f.direct_git)
    }

    /// Detach one branch for a background file operation. The selection is
    /// always node 1, even if a live refresh later reuses its original ID.
    pub fn selection(&self, id: Id) -> Result<Tree, String> {
        if id == 0 {
            return Err("The scan root is protected.".into());
        }
        let selected = self
            .nodes
            .get(id as usize)
            .filter(|n| n.parent != FILE)
            .ok_or("The selection is no longer in the scan.")?;
        let (files, dirs) = self.counts(id);
        let dirs = dirs + u64::from(selected.is_dir());
        let mut copy = Tree {
            root: self.path(selected.parent),
            nodes: Vec::with_capacity((files + dirs + 1) as usize),
            folders: Vec::with_capacity((dirs + 1) as usize),
            free_nodes: vec![],
            free_dirs: vec![],
            candidates: vec![],
            worktrees: vec![],
            skipped: 0,
            links: 0,
            excluded: 0,
            errors: vec![],
            elapsed: self.elapsed,
            space: self.space,
        };
        copy.nodes.push(Node {
            parent: 0,
            dir: 0,
            size: selected.size,
            hint: Hint::None,
            ..self.node(selected.parent).clone()
        });
        copy.folders.push(Folder {
            files,
            dirs,
            git: self.has_git(id),
            incomplete: self.incomplete(id),
            ..Folder::default()
        });

        // Allocate siblings together in scan order. Only pending directories
        // need a stack entry, and no whole-scan ID mapping is required.
        let mut pending = vec![(std::slice::from_ref(&id), 0)];
        while let Some((children, parent)) = pending.pop() {
            let dir = copy.node(parent).dir as usize;
            let start = copy.nodes.len() as Id;
            copy.folders[dir].ids = (start..start + children.len() as Id).collect();
            for &src in children {
                let mut node = self.node(src).clone();
                node.parent = parent;
                if let Some(folder) = self.folder(src) {
                    node.dir = copy.folders.len() as Id;
                    copy.folders.push(Folder {
                        ids: vec![],
                        ..*folder
                    });
                    copy.skipped += folder.direct_skipped;
                    copy.links += folder.direct_links;
                    if !folder.ids.is_empty() {
                        pending.push((&folder.ids, copy.nodes.len() as Id));
                    }
                }
                copy.nodes.push(node);
            }
        }
        copy.index_hints();
        Ok(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_branch_metadata_and_order() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("parent/project");
        fs::create_dir_all(project.join("node_modules/deep")).unwrap();
        fs::create_dir(project.join("empty")).unwrap();
        fs::write(project.join("node_modules/deep/λ.bin"), b"data").unwrap();
        fs::write(project.join(".git"), b"gitdir: example").unwrap();
        fs::write(tmp.path().join("parent/other"), b"unrelated").unwrap();
        let mut live = scan(tmp.path(), &Control::default()).unwrap();
        let path = live.root.join("parent/project");
        let id = live.locate(&path).unwrap();
        // Simulate unreadable entries without relying on OS permissions.
        let dir = live.node(id).dir as usize;
        live.folders[dir].direct_links = 2;
        live.folders[dir].direct_skipped = 1;
        live.folders[dir].incomplete = true;

        let copy = live.selection(id).unwrap();
        assert_eq!(copy.root, path.parent().unwrap());
        assert_eq!(copy.children(0), &[1]);
        assert_eq!(copy.path(1), path);
        assert_eq!(copy.counts(0), (2, 4));
        assert_eq!(copy.node(0).size, live.node(id).size);
        assert_eq!(copy.nodes.len(), 7);
        assert_eq!((copy.skipped, copy.links), (1, 2));
        assert!(copy.incomplete(0) && copy.has_git(0));
        assert_eq!(copy.worktrees, [1]);
        assert_eq!(
            copy.candidates,
            [1, copy.locate(&path.join("node_modules")).unwrap()]
        );

        for (new, node) in copy.iter().skip(1) {
            let old = live.locate(&copy.path(new)).unwrap();
            let original = live.node(old);
            assert_eq!(node.name, original.name);
            assert_eq!(node.is_dir(), original.is_dir());
            assert_eq!(node.size, original.size);
            assert_eq!(node.modified, original.modified);
            assert_eq!(node.modified_nanos, original.modified_nanos);
            assert_eq!(node.hint, original.hint);
            assert_eq!(copy.counts(new), live.counts(old));
            assert_eq!(copy.has_git(new), live.has_git(old));
            assert_eq!(copy.incomplete(new), live.incomplete(old));
            assert!(
                copy.children(new)
                    .iter()
                    .map(|&i| copy.path(i))
                    .eq(live.children(old).iter().map(|&i| live.path(i)))
            );
        }
        let folder = copy.folder(1).unwrap();
        assert!(folder.direct_git);
        assert_eq!((folder.direct_links, folder.direct_skipped), (2, 1));
    }

    #[test]
    fn selection_is_detached_when_refresh_reuses_a_slot() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("first"), b"original").unwrap();
        let ctl = Control::default();
        let mut live = scan(tmp.path(), &ctl).unwrap();
        let first = live.root.join("first");
        let next = live.root.join("next");
        let id = live.locate(&first).unwrap();
        assert!(live.selection(0).is_err());
        assert!(live.selection(Id::MAX).is_err());
        let copy = live.selection(id).unwrap();
        assert_eq!(copy.counts(0), (1, 0));
        assert_eq!(crate::actions::verify(&copy, 1).unwrap(), first);

        fs::remove_file(&first).unwrap();
        let patch = live
            .prepare(std::slice::from_ref(&first), false, &ctl)
            .unwrap();
        live.apply(patch);
        assert!(live.selection(id).is_err());
        fs::write(&next, b"replacement").unwrap();
        let patch = live
            .prepare(std::slice::from_ref(&next), false, &ctl)
            .unwrap();
        live.apply(patch);
        assert_eq!(live.locate(&next), Some(id));
        assert_eq!(copy.path(1), first);
        assert_eq!(copy.node(1).size, 8);
        assert!(crate::actions::verify(&copy, 1).is_err());
    }
}
