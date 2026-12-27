//! Release benchmark. Only files generated in a private temp directory are removed.
use diskmiser::{
    actions::{self, DeleteProgress, DeleteStage},
    scan,
};
use std::{fs, sync::Arc, time::Instant};

fn run(with_progress: bool, groups: usize, per_group: usize) -> f64 {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("site-packages");
    for i in 0..groups {
        let folder = path.join(format!("module_{:04}/src/resources", i));
        fs::create_dir_all(&folder).unwrap();
        for j in 0..per_group {
            fs::write(
                folder.join(format!("component_{:04}.py", j)),
                b"def demo(): pass\n",
            )
            .unwrap();
        }
    }
    let initial = scan::scan(tmp.path(), &Default::default()).unwrap();
    let tree = initial.selection(initial.children(0)[0]).unwrap();
    let start = Instant::now();
    let progress = if with_progress {
        let p = Arc::new(DeleteProgress::new(&tree, 1));
        actions::permanent_with_progress(&tree, 1, &p).unwrap();
        Some(p)
    } else {
        actions::permanent(&tree, 1).unwrap();
        None
    };
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    assert!(!path.try_exists().unwrap());
    if let Some(p) = progress {
        let items = (groups * (per_group + 3) + 1) as u64;
        assert_eq!(p.snapshot(), (DeleteStage::Deleting, items, items));
    }
    elapsed
}
fn main() {
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(12)
        .build_global();
    let mut ratios = Vec::new();
    let blocks = std::env::args()
        .nth(1)
        .map_or(6, |s| s.parse::<usize>().expect("number of blocks"));
    assert!((1..=48).contains(&blocks));
    for mode in [false, true] {
        run(mode, 4, 32);
    }
    println!("Block    Off (ms)    On (ms)");
    for block in 0..blocks {
        let mut times = [0.; 2];
        let first = block % 2 == 0;
        for active in [first, !first, !first, first] {
            times[usize::from(active)] += run(active, 20, 64) / 2.;
        }
        ratios.push((times[1] / times[0]).ln());
        println!("{:5} {:11.3} {:10.3}", block + 1, times[0], times[1]);
    }
    let ratio = (ratios.iter().sum::<f64>() / blocks as f64).exp();
    println!(
        "Geometric mean change {:+.2}% (includes filesystem noise)",
        (ratio - 1.) * 100.
    );
}
