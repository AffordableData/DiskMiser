//! Windows Recycle Bin entries. Names and original locations are display
//! metadata only. Only fresh Shell entries can be passed to the purge API.
use crate::actions::bin_root;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use trash::{TrashItem, os_limited};

/// Only a local drive's actual bin and its descendants get the review action.
pub fn containing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| bin_root(p).is_some())
}

// Windows supplies an absolute Shell parsing path. Accept only a complete
// top-level payload in the requested bin. Never infer one from a child or
// construct an ID from an original path, metadata file or display name.
fn belongs(bin: &Path, item: &TrashItem) -> bool {
    let path = Path::new(&item.id);
    let Some(user) = path.parent() else {
        return false;
    };
    user.parent()
        .is_some_and(|parent| parent.as_os_str().eq_ignore_ascii_case(bin.as_os_str()))
        && user
            .file_name()
            .is_some_and(|sid| sid.as_encoded_bytes().starts_with(b"S-1-"))
        && path
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"$R"))
}

pub fn list(bin: &Path) -> Result<Vec<TrashItem>, String> {
    bin_root(bin).ok_or("Select the Recycle Bin on a local drive.")?;
    let mut items =
        os_limited::list().map_err(|e| format!("Could not read the Windows Recycle Bin. {e}"))?;
    items.retain(|item| belongs(bin, item));
    Ok(items)
}

fn resolve<'a>(
    bin: &Path,
    selected: &[TrashItem],
    current: &'a [TrashItem],
) -> Result<Vec<&'a TrashItem>, String> {
    const CHANGED: &str = "The Recycle Bin selection changed or is ambiguous. Nothing was deleted. Refresh and review it again.";
    if selected.is_empty() || bin_root(bin).is_none() {
        return Err("Select at least one recycled item on one drive.".into());
    }
    let mut by_id = HashMap::new();
    for item in current {
        // TrashItem equality compares only the Shell ID. Reject duplicate IDs
        // and check the other fields too, in case Windows has reused one.
        by_id
            .entry(&item.id)
            .and_modify(|v| *v = None)
            .or_insert(Some(item));
    }
    selected
        .iter()
        .map(|previous| {
            let item = by_id.remove(&previous.id).flatten().ok_or(CHANGED)?;
            if !belongs(bin, item)
                || item.time_deleted != previous.time_deleted
                || item.name != previous.name
                || item.original_parent != previous.original_parent
            {
                return Err(CHANGED.into());
            }
            Ok(item)
        })
        .collect()
}

pub fn purge(bin: &Path, selected: &[TrashItem]) -> Result<String, String> {
    let current = list(bin)?;
    let verified = resolve(bin, selected, &current)?;
    let count = verified.len();
    let ids: HashSet<_> = verified.iter().map(|item| &item.id).collect();
    let result = os_limited::purge_all(verified);
    let after = list(bin).map_err(|e| {
        format!("Could not verify deletion. Refresh the Recycle Bin before retrying. {e}")
    })?;
    let remaining = after.iter().filter(|item| ids.contains(&item.id)).count();
    if let Err(e) = result {
        return Err(format!(
            "Windows reported an error. {remaining} of {count} selected entries remain. {e}"
        ));
    }
    if remaining != 0 {
        return Err(format!(
            "{remaining} of {count} selected entries remain in the Recycle Bin. Refresh and review them."
        ));
    }
    Ok(format!(
        "Permanently deleted {count} selected Recycle Bin {}.",
        if count == 1 { "item" } else { "items" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const BIN: &str = r"D:\$Recycle.Bin";
    fn entry(leaf: &str) -> TrashItem {
        TrashItem {
            id: format!(r"D:\$RECYCLE.BIN\S-1-5-21-0123\{leaf}").into(),
            name: "same.txt".into(),
            original_parent: PathBuf::from(r"D:\projects"),
            time_deleted: 100,
        }
    }
    #[test]
    fn separate_even_identical_original_names_and_dates() {
        let current = [entry("$Rfirst.txt"), entry("$Rsecond.txt")];
        let bin = Path::new(BIN);
        let selected = resolve(bin, &current[1..], &current).unwrap();
        assert_eq!(selected, [&current[1]]);
        assert_eq!(resolve(bin, &current, &current).unwrap().len(), 2);
        assert!(resolve(bin, &[], &current).is_err());
        assert!(resolve(bin, &current, &current[1..]).is_err());
        let duplicate = [current[0].clone(), current[0].clone()];
        assert!(resolve(bin, &duplicate, &current).is_err());
        assert!(resolve(bin, &current[..1], &duplicate).is_err());
        for field in 0..3 {
            let mut stale = current.clone();
            match field {
                0 => stale[1].time_deleted += 1,
                1 => stale[1].name = "different".into(),
                _ => stale[1].original_parent = PathBuf::from(r"D:\different"),
            };
            assert!(resolve(bin, &stale, &current).is_err());
        }
    }
    #[test]
    fn limits_to_exact_shell_payload_on_selected_drive() {
        let bin = Path::new(BIN);
        let i = entry("$Rfolder");
        let path = Path::new(&i.id);
        assert!(
            containing(path)
                .unwrap()
                .as_os_str()
                .eq_ignore_ascii_case(bin.as_os_str())
        );
        assert!(containing(Path::new(r"D:\other\$Recycle.Bin\thing")).is_none());
        assert!(containing(Path::new(r"\\server\share\$Recycle.Bin\thing")).is_none());
        assert!(!belongs(Path::new(r"C:\$Recycle.Bin"), &i));
        for leaf in ["$Imeta", "desktop.ini", r"$Rfolder\$Rnested", r"..\$Rfile"] {
            assert!(!belongs(bin, &entry(leaf)));
        }
    }
}
