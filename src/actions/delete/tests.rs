use super::*;
#[test]
fn reports_each_success_once_and_rejects_changed_selections() {
    let tmp = tempfile::tempdir().unwrap();
    let branch = tmp.path().join("demo");
    fs::create_dir_all(branch.join("empty")).unwrap();
    for i in 0..155 {
        fs::write(branch.join(i.to_string()), "data").unwrap();
    }
    let tree = scan::scan(tmp.path(), &Default::default()).unwrap();
    let id = tree.children(0)[0];
    let stale = DeleteProgress::new(&tree, id);
    fs::write(branch.join("unexpected"), "more").unwrap();
    assert!(permanent_with_progress(&tree, id, &stale).is_err());
    assert_eq!(stale.removed.load(Relaxed), 0);
    assert!(branch.join("0").exists());
    let tree = scan::scan(tmp.path(), &Default::default()).unwrap();
    let id = tree.children(0)[0];
    let progress = DeleteProgress::new(&tree, id);
    permanent_with_progress(&tree, id, &progress).unwrap();
    assert_eq!(progress.snapshot(), (DeleteStage::Deleting, 158, 158));
    assert_eq!(progress.checked.load(Relaxed), 158);
    assert!(!branch.exists());
}

#[test]
fn failed_chunk_only_counts_successful_entries() {
    let tmp = tempfile::tempdir().unwrap();
    for i in 0..6 {
        fs::write(tmp.path().join(i.to_string()), "test").unwrap();
    }
    let t = scan::scan(tmp.path(), &Default::default()).unwrap();
    let completed = AtomicU64::new(0);
    let ids = t.children(0);
    let result = visit(&t, ids, Some(&completed), |_, id, _| {
        if id == ids[3] {
            Err("stop".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(result, Err("stop".into()));
    assert_eq!(completed.load(Relaxed), 3);
}

#[test]
#[ignore = "isolated release-mode timing of contended progress publication"]
fn measure_progress_publication() {
    let count = AtomicU64::new(0);
    let mut timings = Vec::new();
    let workers = pool().unwrap();
    const N: usize = 1_000_000;
    for _ in 0..11 {
        let start = std::time::Instant::now();
        workers.install(|| {
            (0..N).into_par_iter().for_each(|_| {
                count.fetch_add(32, Relaxed);
            })
        });
        timings.push(start.elapsed().as_nanos() as f64 / N as f64);
    }
    timings.sort_by(f64::total_cmp);
    println!(
        "median {:.2} ns per contended counter update, max {:.2} ns",
        timings[5], timings[10]
    );
    assert_eq!(count.load(Relaxed), 11 * N as u64 * 32);
}
