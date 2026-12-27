//! Time a real metadata-only scan without opening a window or invoking Git.
use diskmiser::scan::{Control, scan};
use std::path::PathBuf;

fn main() -> Result<(), String> {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("Pass a folder")?;
    let t = scan(&root, &Control::default())?;
    let (files, dirs) = t.counts(0);
    println!(
        "{files} files, {dirs} folders, {} bytes, {} candidate worktrees, {} skipped, {} links/special, {:.3}s",
        t.node(0).size,
        t.worktrees.len(),
        t.skipped,
        t.links,
        t.elapsed.as_secs_f64()
    );
    Ok(())
}
