//! Exercise the actual console entry point, always rooted at a disposable fixture.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    time::{Duration, UNIX_EPOCH},
};

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir_all(p.join("photos/raw")).unwrap();
    fs::create_dir_all(p.join("work/target")).unwrap();
    fs::write(p.join("photos/raw/large.JPG"), [0; 2048]).unwrap();
    fs::write(p.join("photos/small.jpg"), [0; 1024]).unwrap();
    fs::write(p.join("top file.bin"), [0; 1536]).unwrap();
    fs::write(p.join("work/target/output.bin"), [0; 32]).unwrap();
    fs::write(p.join("work/.git"), "marker").unwrap();
    fs::write(p.join("work/note"), "note").unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_diskmiser-cli"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text_report(dir: &Path, args: &[&str]) -> String {
    let output = run(dir, args);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn document(dir: &Path, args: &[&str], expected: i32) -> Value {
    let mut flags = vec!["--json"];
    flags.extend_from_slice(args);
    let result = run(dir, &flags);
    assert_eq!(result.status.code(), Some(expected), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["schema_version"], 1);
    data
}

#[test]
fn default_top_depth_and_full_totals() {
    let dir = fixture();
    let data = document(dir.path(), &["-n", "2"], 0);
    let report = &data["reports"][0];
    let summary = &report["summary"];
    assert_eq!(summary["bytes"], 4650);
    assert_eq!(summary["files"], 6);
    assert_eq!(summary["folders"], 4);
    assert_eq!(summary["matches"], 3);
    assert_eq!(summary["partial"], false);
    let entries = report["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], "directory");
    assert_eq!(entries[0]["bytes"], 3072);
    assert_eq!(entries[0]["files"], 2);
    assert_eq!(entries[0]["folders"], 1);
    assert!(entries[0]["percent"].as_f64().unwrap() > 66.);
    assert_eq!(entries[1]["kind"], "file");
    assert!(
        entries[1]["path"]
            .as_str()
            .unwrap()
            .ends_with("top file.bin")
    );
    let data = document(
        dir.path(),
        &["-d", "2", "--dirs", "-n", "0", "--sort", "count"],
        0,
    );
    let rows = data["reports"][0]["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["files"], 3);
    let data = document(dir.path(), &["--all", "-d", "0"], 0);
    assert_eq!(data["reports"][0]["summary"]["bytes"], 4650);
    assert_eq!(data["reports"][0]["entries"], serde_json::json!([]));
}

#[test]
fn depth_expands_each_top_folder_unless_flat_or_json() {
    let dir = fixture();
    let tree = text_report(dir.path(), &["-n", "1", "-d", "3"]);
    let photos = tree.find("── photos").unwrap();
    let raw = tree.find("── raw").unwrap();
    let large = tree.find("── large.JPG").unwrap();
    assert!(photos < raw && raw < large, "{tree}");
    assert!(!tree.contains("small.jpg") && !tree.contains("top file.bin"));

    let flat = text_report(dir.path(), &["--flat", "-n", "1", "-d", "3"]);
    assert!(flat.contains("photos") && !flat.contains("large.JPG"));
    assert!(!flat.contains("──"));
    let data = document(dir.path(), &["-n", "1", "-d", "3"], 0);
    let report = &data["reports"][0];
    assert_eq!(report["summary"]["matches"], 10);
    assert_eq!(report["entries"].as_array().unwrap().len(), 1);
    assert_eq!(report["entries"][0]["bytes"], 3072);
}

#[test]
fn tree_depth_keeps_descendant_sizes_and_sort_applies_within_folders() {
    let dir = fixture();
    let tree = text_report(
        dir.path(),
        &["--tree", "--no-bars", "--bytes", "-n", "0", "-d", "2"],
    );
    assert!(tree.contains("├── photos") && tree.contains("└── work"));
    let raw = tree.lines().find(|line| line.contains("── raw")).unwrap();
    assert!(raw.contains('│') && raw.contains("2048"), "{tree}");
    assert!(tree.contains("small.jpg") && tree.contains("top file.bin"));
    assert!(!tree.contains("large.JPG") && !tree.contains("output.bin"));
    assert!(!tree.lines().any(|s| s.contains("──") && s.contains('#')));

    let dirs = text_report(dir.path(), &["-T", "--dirs", "-n", "1", "-d", "2", "-r"]);
    assert!(dirs.contains("── work") && dirs.contains("── target"));
    assert!(!dirs.contains("── photos") && !dirs.contains("── note"));

    let total = text_report(dir.path(), &["--tree", "--bytes", "-d", "0"]);
    assert!(total.contains("4650") && !total.contains("──"));
}

#[test]
fn filtering_prunes_before_scanning_and_sorts_after_sizing() {
    let dir = fixture();
    let data = document(
        dir.path(),
        &[
            "-x",
            "-f",
            "--exclude",
            "target",
            "--exclude",
            "photos/*.jpg",
            "--min-size",
            "1.5KiB",
            "-r",
            "-t",
            "2",
        ],
        0,
    );
    let report = &data["reports"][0];
    assert_eq!(report["summary"]["bytes"], 3594);
    assert_eq!(report["summary"]["excluded"], 2);
    assert_eq!(report["entries"][0]["bytes"], 1536);
    assert_eq!(report["entries"][1]["bytes"], 2048);
    assert_eq!(report["entries"].as_array().unwrap().len(), 2);
    let data = document(dir.path(), &["-f", "--min-size", "1.50001K"], 0);
    assert_eq!(data["reports"][0]["summary"]["matches"], 1);
}

#[test]
fn groups_hints_and_ages() {
    let dir = fixture();
    let data = document(dir.path(), &["--extensions", "--min-size", "3KiB"], 0);
    let group = &data["reports"][0]["entries"][0];
    assert_eq!(group["kind"], "extension");
    assert_eq!(group["extension"], "jpg");
    assert_eq!(group["bytes"], 3072);
    assert_eq!(group["files"], 2);
    assert!(group["path"].is_null());
    let data = document(dir.path(), &["--cleanup"], 0);
    assert_eq!(data["reports"][0]["entries"][0]["hint"], "Worktree");
    assert_eq!(data["reports"][0]["entries"][1]["hint"], "Build");
    let data = document(dir.path(), &["--worktrees"], 0);
    assert_eq!(data["reports"][0]["summary"]["matches"], 1);
    fs::OpenOptions::new()
        .write(true)
        .open(dir.path().join("work/note"))
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_500_000_000))
        .unwrap();
    let data = document(
        dir.path(),
        &["--files", "--sort", "modified", "--reverse", "--top", "1"],
        0,
    );
    assert_eq!(
        data["reports"][0]["entries"][0]["modified_unix"],
        1_500_000_000
    );
}

#[test]
fn roots_are_independent_even_on_failure() {
    let dir = fixture();
    fs::create_dir(dir.path().join("empty")).unwrap();
    let data = document(dir.path(), &["--summary", "photos", "missing", "empty"], 1);
    let roots = data["reports"].as_array().unwrap();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0]["summary"]["bytes"], 3072);
    assert_eq!(roots[1]["summary"]["bytes"], 0);
    assert_eq!(data["errors"][0]["path"], "missing");
    for args in [
        ["--files", "--dirs"],
        ["--tree", "--files"],
        ["--tree", "--json"],
        ["--tree", "--extensions"],
        ["--tree", "--flat"],
        ["--min-size", "16EiB"],
        ["--min-size", "NaN"],
        ["--threads", "0"],
        ["--exclude", "[bad"],
    ] {
        assert_eq!(run(dir.path(), &args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn text_is_readable_and_sends_no_progress_to_pipes() {
    let dir = fixture();
    let output = run(
        dir.path(),
        &["--bytes", "--no-bars", "--files", "--top", "2"],
    );
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("2048") && text.contains("top file.bin"));
    assert!(text.contains("2 of 6 matches") && !text.contains("small.jpg"));
}
