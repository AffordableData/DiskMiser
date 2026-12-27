use super::*;
use std::fs;

#[test]
#[ignore = "headless release benchmark of Operations frame layout and tessellation"]
fn measure_delete_window() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("example"), "test").unwrap();
    let tree = scan::scan(tmp.path(), &Control::default()).unwrap();
    let p = Arc::new(actions::DeleteProgress::new(&tree, 1));
    actions::permanent_with_progress(&tree, 1, &p).unwrap();
    let ctx = Context::default();
    theme::configure(&ctx);
    for rows in [1, 3] {
        let mut ops = Operations {
            visible: true,
            ..Default::default()
        };
        for i in 0..rows {
            ops.jobs.push(Operation {
                number: i,
                kind: Kind::Permanent,
                source: PathBuf::from("example/projects/folder/site-packages"),
                locks: vec![],
                changes: vec![],
                state: State::Running(mpsc::channel().1),
                archive: None,
                deletion: None,
                started: Instant::now(),
                duration: Duration::ZERO,
            });
        }
        let mut results = [Vec::new(), Vec::new()];
        for round in 0..12 {
            for idx in [round % 2, 1 - round % 2] {
                for job in &mut ops.jobs {
                    job.deletion = (idx == 1).then(|| p.clone());
                }
                let now = Instant::now();
                for _ in 0..100 {
                    let frame = ctx.run(Default::default(), |ctx| ops.show(ctx));
                    std::hint::black_box(ctx.tessellate(frame.shapes, frame.pixels_per_point));
                }
                results[idx].push(now.elapsed().as_secs_f64() * 10_000.);
            }
        }
        for values in &mut results {
            values.sort_by(f64::total_cmp);
        }
        let old = results[0][6];
        let new = results[1][6];
        println!(
            "{rows} operations: spinner {old:.2} us/frame, progress {new:.2} us/frame, change {:.4}% of one core at 85 ms",
            (new - old) / 850.
        );
    }
}

fn wait_for(ops: &mut Operations, done: impl Fn(&Operations) -> bool) {
    let start = Instant::now();
    loop {
        ops.tick();
        if done(ops) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "jobs did not settle"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

// Hold a slot deterministically without requiring a large archive or slow disk.
fn hold(ops: &mut Operations, path: &Path) {
    let dest = archive::destination(path).unwrap();
    ops.submit(
        Kind::Zip { recycle: false },
        path.to_owned(),
        vec![dest],
        vec![],
        |progress| {
            let p = progress.unwrap();
            Ok(Box::new(move || {
                let start = Instant::now();
                while !p.cancel.load(Relaxed) && start.elapsed() < Duration::from_secs(12) {
                    thread::sleep(Duration::from_millis(3));
                }
                Err("Archive canceled. Source kept.".into())
            }))
        },
    );
}

#[test]
fn two_archives_allow_an_independent_delete_and_individual_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let disposable = root.join("delete-this.txt");
    fs::write(&disposable, "temporary test file").unwrap();
    let t = Arc::new(scan::scan(&root, &Control::default()).unwrap());
    let mut ops = Operations::default();
    hold(&mut ops, &root.join("A"));
    hold(&mut ops, &root.join("B"));
    wait_for(&mut ops, |o| o.jobs.iter().all(Operation::running));
    hold(&mut ops, &root.join("C"));
    hold(&mut ops, &root.join("D"));
    ops.permanent(t.clone(), t.locate(&disposable).unwrap());
    ops.visible = false;
    wait_for(&mut ops, |o| {
        !o.jobs[4].active()
            && o.jobs[2..4]
                .iter()
                .all(|j| matches!(j.state, State::Queued(_)))
    });
    assert!(!disposable.exists());
    assert!(ops.refresh.contains(&disposable));
    assert!(!ops.visible);
    ops.jobs[2].cancel();
    ops.jobs[0].cancel();
    wait_for(&mut ops, |o| o.jobs[3].running());
    assert!(matches!(ops.jobs[0].state, State::Canceled(_)));
    assert!(matches!(ops.jobs[2].state, State::Canceled(_)));
    assert!(ops.jobs[1].running());
    assert_eq!(ops.active(), 2);
    for job in &mut ops.jobs {
        job.cancel();
    }
    wait_for(&mut ops, |o| o.active() == 0);
}

#[test]
fn reservations_protect_ancestors_children_outputs_and_temporary_files() {
    let mut ops = Operations::default();
    let src = Path::new("data/reports");
    hold(&mut ops, src);
    let temp = PathBuf::from("data/.diskmiser-temp");
    *ops.jobs[0]
        .archive
        .as_ref()
        .unwrap()
        .temp_path
        .lock()
        .unwrap() = Some(temp.clone());
    for name in [
        "data",
        "data/reports",
        "data/reports/notes",
        "data/reports.zip",
        "data/.diskmiser-temp",
    ] {
        ops.submit(Kind::Permanent, PathBuf::from(name), vec![], vec![], |_| {
            panic!("conflicting job must not start")
        });
        assert!(ops.jobs.last().unwrap().failed());
    }
    assert!(!ops.jobs[0].conflicts(Kind::Move, &[key(Path::new("data/reports-old"))]));
    #[cfg(windows)]
    assert!(ops.jobs[0].conflicts(Kind::Move, &[key(Path::new(r"DATA\Reports"))]));
    wait_for(&mut ops, |o| o.jobs[0].running());
    let ctl = ops.scan_control();
    assert!(ctl.is_temporary(&temp));
    assert!(!ctl.is_temporary(src));
    ops.jobs[0].cancel();
    wait_for(&mut ops, |o| o.active() == 0);
    assert!(!ops.jobs[0].conflicts(Kind::Move, &[key(src)]));
}

#[test]
fn queued_work_rechecks_the_confirmed_selection_after_scan_switch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let item = root.join("example.txt");
    fs::write(&item, "version one").unwrap();
    let t = Arc::new(scan::scan(&root, &Control::default()).unwrap());
    let id = t.locate(&item).unwrap();
    let mut ops = Operations::default();
    for name in ["first", "second"] {
        hold(&mut ops, &root.join(name));
    }
    wait_for(&mut ops, |o| o.jobs.iter().all(Operation::running));
    let dest = archive::destination(&item).unwrap();
    let weak = Arc::downgrade(&t);
    ops.archive(t, id, Compression::Fast, false, dest.clone());
    wait_for(&mut ops, |o| matches!(o.jobs[2].state, State::Queued(_)));
    assert!(
        weak.upgrade().is_none(),
        "queued work retained the entire scan"
    );
    fs::write(&item, "new unrelated contents").unwrap();
    for job in &mut ops.jobs[..2] {
        job.cancel();
    }
    wait_for(&mut ops, |o| o.active() == 0);
    assert!(ops.jobs[2].failed());
    assert!(!dest.exists());
    assert_eq!(fs::read_to_string(&item).unwrap(), "new unrelated contents");
}

#[test]
fn refreshed_siblings_and_new_scans_skip_only_the_active_zip_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let mut tree = scan::scan(&root, &Control::default()).unwrap();
    let mut ops = Operations::default();
    hold(&mut ops, &root.join("reports"));
    wait_for(&mut ops, |o| o.jobs[0].running());
    let ctl = ops.scan_control();
    let temp = root.join(".diskmiser-tmp");
    let other = root.join(".diskmiser-mine");
    let output = root.join("sibling.zip");
    *ops.jobs[0]
        .archive
        .as_ref()
        .unwrap()
        .temp_path
        .lock()
        .unwrap() = Some(temp.clone());
    for path in [&temp, &other, &output] {
        fs::write(path, "data").unwrap();
    }
    let patch = tree
        .prepare(std::slice::from_ref(&output), true, &ctl)
        .unwrap();
    tree.apply(patch);
    for t in [&tree, &scan::scan(&root, &ctl).unwrap()] {
        assert!(t.locate(&temp).is_none());
        assert!(t.locate(&other).is_some());
        assert!(t.locate(&output).is_some());
    }
    ops.jobs[0].cancel();
    wait_for(&mut ops, |o| o.active() == 0);
    assert!(!ops.scan_control().is_temporary(&temp));
}

#[test]
fn closing_waits_for_jobs_even_when_the_operations_window_was_hidden() {
    use eframe::egui::{RawInput, ViewportCommand, ViewportEvent, ViewportId};
    let mut app = App::default();
    hold(&mut app.operations, Path::new("data/reports"));
    wait_for(&mut app.operations, |o| o.jobs[0].running());
    app.operations.visible = false;
    let ctx = Context::default();
    let mut close = RawInput::default();
    close
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(ViewportEvent::Close);
    let output = ctx.run(close, |ctx| app.poll_operations(ctx));
    assert!(
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::CancelClose)
    );
    assert!(app.operations.visible && app.operations.close_pending);
    app.operations.jobs[0].cancel();
    wait_for(&mut app.operations, |o| o.active() == 0);
    let output = ctx.run(Default::default(), |ctx| app.poll_operations(ctx));
    assert!(
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close)
    );
}

#[cfg(windows)]
#[test]
fn recycling_and_emptying_the_same_bin_are_mutually_exclusive() {
    let mut ops = Operations::default();
    // Synthetic reservations only. This never calls the OS trash API.
    ops.submit(
        Kind::Empty,
        PathBuf::from(r"D:\$Recycle.Bin"),
        vec![],
        vec![],
        |_| Ok(Box::new(|| Ok(String::new()))),
    );
    let bin = &ops.jobs[0];
    assert!(bin.conflicts(Kind::Trash, &[key(Path::new(r"d:\to-delete"))]));
    assert!(bin.conflicts(
        Kind::Zip { recycle: true },
        &[key(Path::new(r"D:\archive"))]
    ));
    assert!(!bin.conflicts(Kind::Trash, &[key(Path::new(r"C:\other"))]));
    assert!(bin.conflicts(Kind::Purge, &[key(Path::new(r"D:\$Recycle.Bin"))]));
    ops.jobs[0].kind = Kind::Purge;
    let selection = &ops.jobs[0];
    assert!(selection.conflicts(Kind::Empty, &[key(Path::new(r"D:\$Recycle.Bin"))]));
    assert!(selection.conflicts(Kind::Trash, &[key(Path::new(r"D:\example"))]));
    assert!(selection.conflicts(
        Kind::Zip { recycle: true },
        &[key(Path::new(r"D:\example"))]
    ));
    assert!(!selection.conflicts(Kind::Trash, &[key(Path::new(r"C:\example"))]));
    assert!(!selection.conflicts(Kind::Permanent, &[key(Path::new(r"D:\example"))]));
}
