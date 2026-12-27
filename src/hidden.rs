use super::*;
use std::path::Path;
/// A display projection. The scanner snapshot used by file actions is always
/// complete, including any hidden entries.
#[derive(Default)]
pub struct Hidden {
    pub paths: HashSet<PathBuf>,
    sub: HashMap<Id, u64>,
    children: HashMap<Id, Vec<Id>>,
    candidates: Vec<Id>,
    worktrees: Vec<Id>,
}
impl Hidden {
    pub fn size(&self, t: &Tree, id: Id) -> u64 {
        t.node(id)
            .size
            .saturating_sub(self.sub.get(&id).copied().unwrap_or(0))
    }
    pub fn includes_hidden(&self, id: Id) -> bool {
        self.sub.contains_key(&id)
    }
    pub fn rank(&self, t: &Tree, ids: &mut [Id]) {
        if !self.paths.is_empty() {
            ids.sort_by_key(|&id| std::cmp::Reverse(self.size(t, id)));
        }
    }
    pub fn children<'a>(&'a self, t: &'a Tree, id: Id) -> &'a [Id] {
        self.children
            .get(&id)
            .map_or_else(|| t.children(id), Vec::as_slice)
    }
    pub fn candidates<'a>(&'a self, t: &'a Tree) -> &'a [Id] {
        if self.paths.is_empty() {
            &t.candidates
        } else {
            &self.candidates
        }
    }
    pub fn worktrees<'a>(&'a self, t: &'a Tree) -> &'a [Id] {
        if self.paths.is_empty() {
            &t.worktrees
        } else {
            &self.worktrees
        }
    }
    pub fn contains(paths: &HashSet<PathBuf>, p: &Path) -> bool {
        p.ancestors().any(|a| paths.contains(a))
    }
    pub fn rebuild(&mut self, t: &Tree) {
        self.sub.clear();
        self.children.clear();
        self.paths.retain(|p| t.locate(p).is_some());
        if self.paths.is_empty() {
            return;
        }
        for path in &self.paths {
            if let Some(id) = t.locate(path)
                && !path.ancestors().skip(1).any(|p| self.paths.contains(p))
            {
                for key in t.ancestors(id) {
                    *self.sub.entry(key).or_default() += t.node(id).size
                }
            }
        }
        for &id in self.sub.keys() {
            let mut visible: Vec<_> = t
                .children(id)
                .iter()
                .copied()
                .filter(|&key| !self.sub.contains_key(&key) || !self.paths.contains(&t.path(key)))
                .collect();
            visible.sort_by_key(|&key| std::cmp::Reverse(self.size(t, key)));
            self.children.insert(id, visible);
        }
        let visible = |&&id: &&Id| !Self::contains(&self.paths, &t.path(id));
        let mut candidates: Vec<_> = t.candidates.iter().filter(visible).copied().collect();
        let mut worktrees: Vec<_> = t.worktrees.iter().filter(visible).copied().collect();
        self.rank(t, &mut candidates);
        self.rank(t, &mut worktrees);
        self.candidates = candidates;
        self.worktrees = worktrees;
    }
}
impl App {
    pub fn hide(&mut self, t: &Tree, id: Id) {
        if id == 0 {
            return;
        }
        self.hidden.paths.insert(t.path(id));
        for key in self.extra.drain() {
            self.hidden.paths.insert(t.path(key));
        }
        self.hidden.rebuild(t);
        while self.folder != 0 && Hidden::contains(&self.hidden.paths, &t.path(self.folder)) {
            self.folder = t.node(self.folder).parent;
        }
        self.selected = self.folder;
        self.back.clear();
        self.forward.clear();
        self.git
            .chosen
            .retain(|key| !Hidden::contains(&self.hidden.paths, &t.path(*key)));
        self.filter.invalidate()
    }
    pub fn show_hidden(&mut self) {
        self.hidden = Hidden::default();
        self.filter.invalidate()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hiding_changes_only_visible_totals() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target/a"), [1; 17]).unwrap();
        std::fs::write(dir.path().join("b"), [2; 10]).unwrap();
        let t = scan::scan(dir.path(), &Control::default()).unwrap();
        let mut app = App::default();
        app.hide(&t, t.search("target")[0]);
        assert_eq!(app.hidden.size(&t, 0), 10);
        assert_eq!(app.rows(&t).len(), 1);
        assert_eq!(t.node(0).size, 27);
        app.show_hidden();
        assert_eq!(app.rows(&t).len(), 2);
    }
}
