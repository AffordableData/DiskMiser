#![cfg(all(windows, feature = "gui"))]

use diskmiser::bin::purge;
use std::{fs, path::Path};
use trash::{
    TrashItem,
    os_limited::{list, restore_all},
};

fn matches_path(item: &TrashItem, path: &Path) -> bool {
    item.original_parent == path.parent().unwrap()
        && item.name.as_os_str() == path.file_name().unwrap()
}

fn unique<'a>(items: &'a [TrashItem], path: &Path) -> &'a TrashItem {
    let mut matches = items.iter().filter(|item| matches_path(item, path));
    let item = matches.next().expect("fixture missing from Recycle Bin");
    assert!(matches.next().is_none(), "ambiguous fixture");
    item
}

// On a failed assertion, restore only the unique paths checked absent
// before the test. Never empty the bin or purge anything during cleanup.
struct RecoverOnFailure<'a>([&'a Path; 3]);

impl Drop for RecoverOnFailure<'_> {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Ok(items) = list()
        {
            for path in self.0 {
                let mut matches = items.iter().filter(|item| matches_path(item, path));
                if let Some(item) = matches.next()
                    && matches.next().is_none()
                    && matches!(path.try_exists(), Ok(false))
                {
                    let _ = restore_all([item.clone()]);
                }
            }
        }
    }
}

#[test]
#[ignore = "uses only newly created disposable fixtures in the real Windows Recycle Bin"]
fn purge_selected_recycled_items_preserves_their_neighbor() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let bin = root.ancestors().last().unwrap().join("$Recycle.Bin");
    assert!(diskmiser::actions::bin_root(&bin).is_some());
    let selected = root.join("diskmiser-purge.txt");
    let folder = root.join("diskmiser-purge-folder");
    let keep = root.join("diskmiser-restore.txt");
    assert!(!list().unwrap().iter().any(|item| {
        matches_path(item, &selected) || matches_path(item, &keep) || matches_path(item, &folder)
    }));
    let _cleanup = RecoverOnFailure([&selected, &keep, &folder]);
    fs::write(&selected, b"selected fixture").unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("child.txt"), b"nested fixture").unwrap();
    fs::write(&keep, b"surviving fixture").unwrap();
    trash::delete(&selected).unwrap();
    trash::delete(&folder).unwrap();
    trash::delete(&keep).unwrap();
    assert!(
        !selected.try_exists().unwrap()
            && !keep.try_exists().unwrap()
            && !folder.try_exists().unwrap()
    );

    let before = list().unwrap();
    let target = unique(&before, &selected);
    let recycled_folder = unique(&before, &folder);
    let survivor = unique(&before, &keep);
    assert!(target.id != survivor.id);
    purge(&bin, &[target.clone(), recycled_folder.clone()]).unwrap();

    let after = list().unwrap();
    assert!(!after.iter().any(|entry| entry.id == target.id
        || entry.id == recycled_folder.id
        || matches_path(entry, &selected)
        || matches_path(entry, &folder)));
    let remaining = unique(&after, &keep);
    assert!(remaining.id == survivor.id);
    assert_eq!(remaining.time_deleted, survivor.time_deleted);
    assert!(purge(&bin, &[remaining.clone(), target.clone()]).is_err());
    restore_all([remaining.clone()]).unwrap();
    assert_eq!(fs::read(keep.as_path()).unwrap(), b"surviving fixture");
    assert!(!selected.try_exists().unwrap());
}
