//! Release-only diagnostic. Times verification separately from ZIP creation.
use super::*;
use std::time::Instant;

fn csv_block() -> Vec<u8> {
    let mut block = Vec::with_capacity(1024 * 1024);
    let mut state = 13_u64;
    while block.len() < 1024 * 1024 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        writeln!(
            block,
            "{state:020},group-{},sample,{},item-{:09},2026-01-01,{}",
            state % 64,
            state % 1000,
            state >> 35,
            state & 255
        )
        .unwrap();
    }
    block.truncate(1024 * 1024);
    block
}

#[test]
#[ignore = "builds large disposable ZIPs in target and reports median verification time"]
fn measure_verification() {
    for case in ["multi-csv", "small-files", "stored", "single-csv"] {
        measure(case, 5);
    }
}

#[test]
#[ignore = "large ZIP64 stress test, requires 25 GiB free in target"]
fn verify_large_archive() {
    measure("zip64", 1);
}

fn measure(case: &str, runs: usize) {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&target).unwrap();
    let data = csv_block();
    let tmp = tempfile::tempdir_in(&target).unwrap();
    let dir = tmp.path().join("source");
    fs::create_dir(&dir).unwrap();
    let write = |name: &str, mib: usize| {
        let mut out = File::create(dir.join(name)).unwrap();
        for _ in 0..mib {
            out.write_all(&data).unwrap();
        }
    };
    match case {
        "zip64" => {
            assert!(fs2::available_space(&target).unwrap() >= 25 << 30);
            write("largest.csv", 2080);
            for i in 0..34 {
                write(&format!("{i}.csv"), 320);
            }
            for i in 0..10 {
                write(&format!("{i}.xlsx"), 110);
            }
            for i in 0..5500 {
                let folder = dir.join(format!("d{i}"));
                fs::create_dir(&folder).unwrap();
                for j in 0..8 {
                    fs::write(folder.join(format!("{j}.py")), &data[..5500]).unwrap();
                }
            }
        }
        "multi-csv" => {
            write("largest.csv", 128);
            for i in 0..21 {
                write(&format!("{i}.csv"), 32);
            }
        }
        "small-files" => {
            for i in 0..384 {
                let folder = dir.join(format!("d{i}"));
                fs::create_dir(&folder).unwrap();
                for j in 0..8 {
                    fs::write(folder.join(format!("{j}.py")), &data[..5500]).unwrap();
                }
            }
        }
        "stored" => {
            for i in 0..4 {
                write(&format!("{i}.xlsx"), 32);
            }
        }
        "single-csv" => write("large.csv", 128),
        _ => unreachable!(),
    }
    let t = scan::scan(tmp.path(), &Default::default()).unwrap();
    let id = t.children(0)[0];
    let mut zip = tempfile::NamedTempFile::new_in(tmp.path()).unwrap();
    let start = Instant::now();
    write_zip(&t, id, &mut zip, Compression::Fast, &Progress::default()).unwrap();
    let write_time = start.elapsed().as_secs_f64();
    let mut times = Vec::new();
    if case == "zip64" {
        assert!(zip.as_file().metadata().unwrap().len() > u32::MAX as u64);
    }
    for run in 0..=runs {
        let p = Progress::default();
        let start = Instant::now();
        verify_zip(&t, id, &zip, &p).unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(p.done.load(Relaxed), t.node(id).size);
        assert_eq!(p.files.load(Relaxed), t.counts(id).0);
        if run != 0 {
            times.push(elapsed);
        } else if case == "zip64" {
            println!("First verification after writing: {elapsed:.3}s");
        }
    }
    times.sort_by(f64::total_cmp);
    let size = t.node(id).size as f64 / 1048576.;
    let packed = zip.as_file().metadata().unwrap().len() as f64 / 1048576.;
    println!(
        "{case}: {size:.1} MiB to {packed:.1} MiB, write {write_time:.3}s, verify {:.3}s ({:.0} MiB/s) {times:.3?}",
        times[runs / 2],
        size / times[runs / 2]
    );
}
