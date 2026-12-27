//! Read-only disk usage reports. Keep the paths in the scanner until the
//! final rows are known so a small top-N query stays cheap on large disks.
use clap::{ArgGroup, Parser, ValueEnum};
use diskmiser::scan::{self, Control, Hint, Id, ScanOptions, Tree};
use globset::{Glob, GlobSetBuilder};
use serde_json::json;
use std::{
    cmp::Ordering,
    collections::HashMap,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "diskmiser-cli",
    version,
    about = "Rank local storage by logical file size, file count or modification time",
    group(ArgGroup::new("view").args(["all", "files", "dirs", "extensions", "cleanup", "worktrees", "summary"])),
    after_help = r"Examples
  Show the three largest subfolders at each level, three levels deep.
    diskmiser-cli . --tree --dirs -n 3 -d 3

  Show two levels of files and folders, skipping node_modules entirely.
    diskmiser-cli . -d 2 -n 5 --exclude node_modules

  Follow the largest item in each folder down to four levels.
    diskmiser-cli . -n 1 -d 4

  Rank the ten largest entries across two levels in a single list.
    diskmiser-cli . --flat -d 2 -n 10

  Return up to ten files of at least 100 MiB as JSON for a script.
    diskmiser-cli . --files --min-size 100MiB -n 10 --json

  Group files by extension and show the most common types first.
    diskmiser-cli . --extensions --sort count

  List possible Git worktrees by folder timestamp, oldest first.
    diskmiser-cli . --worktrees --sort modified --reverse

Exit codes
  0 success, 1 failed scan or output, 2 invalid arguments, 3 partial scan."
)]
struct Args {
    /// Folders or drives to report separately. Defaults to the current folder.
    #[arg(value_name = "PATH", default_value = ".")]
    paths: Vec<PathBuf>,

    /// Limit per folder in trees (default 5) or per root in lists (default 20). 0 shows all.
    #[arg(short = 'n', long, value_name = "N")]
    top: Option<usize>,

    /// Levels to show. Plain text uses a tree at depth 2 or more. 0 shows totals only.
    #[arg(short, long, value_name = "LEVELS")]
    depth: Option<usize>,

    /// Show a tree, three levels deep by default. Add --dirs for folders only.
    #[arg(short = 'T', long, conflicts_with_all = ["flat", "files", "extensions", "cleanup", "worktrees", "summary", "json"])]
    tree: bool,

    /// Keep a single ranked list even when -d is greater than 1.
    #[arg(long)]
    flat: bool,

    /// Include both files and directories recursively.
    #[arg(short, long)]
    all: bool,
    /// Rank individual files recursively.
    #[arg(short, long)]
    files: bool,
    /// Rank directories recursively, including the sizes of their descendants.
    #[arg(long)]
    dirs: bool,
    /// Group files by final extension, ignoring case.
    #[arg(long)]
    extensions: bool,
    /// Show cleanup suggestions and their reasons. Does not delete anything.
    #[arg(long)]
    cleanup: bool,
    /// List candidate linked Git worktrees. Does not run Git.
    #[arg(long)]
    worktrees: bool,
    /// Show one total per root.
    #[arg(short, long)]
    summary: bool,

    /// Minimum bytes per row, accepting binary suffixes such as 500K or 1.5GiB.
    #[arg(long, value_parser = parse_bytes, default_value = "0")]
    min_size: u64,
    /// Rank largest or newest first. Count means contained files.
    #[arg(long, value_enum, default_value = "size")]
    sort: Sort,
    /// Rank smallest or oldest first.
    #[arg(short, long)]
    reverse: bool,
    /// Skip matching basenames or relative paths during scanning. Repeatable.
    #[arg(long, value_name = "GLOB")]
    exclude: Vec<Glob>,
    /// Stay on the filesystem of each root. Links are always skipped.
    #[arg(short = 'x', long)]
    one_file_system: bool,
    /// Limit scanner threads (1 to 128).
    #[arg(short, long, value_parser = clap::value_parser!(u16).range(1..=128))]
    threads: Option<u16>,

    /// Emit one JSON document with raw byte counts on stdout.
    #[arg(short, long)]
    json: bool,
    /// Print exact byte counts instead of human-readable units.
    #[arg(short, long)]
    bytes: bool,
    /// Omit the size bars in text output.
    #[arg(long)]
    no_bars: bool,
    /// Disable terminal progress on stderr.
    #[arg(long)]
    no_progress: bool,
}
#[derive(Clone, Copy, ValueEnum)]
enum Sort {
    Size,
    Count,
    Modified,
}

// Use fixed point so a minimum is rounded up, including above 2^53.
fn parse_bytes(s: &str) -> Result<u64, String> {
    let bad = "expected bytes or a size like 1.5GiB";
    let at = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (number, unit) = s.split_at(at);
    let power = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 1,
        "m" | "mb" | "mib" => 2,
        "g" | "gb" | "gib" => 3,
        "t" | "tb" | "tib" => 4,
        "p" | "pb" | "pib" => 5,
        "e" | "eb" | "eib" => 6,
        _ => return Err(bad.into()),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
    if fraction.len() > 9 {
        return Err("use at most nine decimal places".into());
    }
    let whole = whole.parse::<u64>().map_err(|_| bad)? as u128;
    let scale = 10_u128.pow(fraction.len() as u32);
    let fraction = fraction.parse::<u128>().map_err(|_| bad)?;
    let multiplier = 1024_u128.pow(power);
    let bytes = whole * multiplier + (fraction * multiplier).div_ceil(scale);
    u64::try_from(bytes).map_err(|_| "size exceeds u64".into())
}

impl Args {
    fn tree_mode(&self) -> bool {
        self.tree
            || (self.depth.is_some_and(|d| d >= 2)
                && !self.flat
                && !self.json
                && !self.summary
                && !self.recursive_view())
    }
    fn recursive_view(&self) -> bool {
        self.all || self.files || self.dirs || self.extensions || self.cleanup || self.worktrees
    }
    fn top(&self) -> usize {
        self.top.unwrap_or(if self.tree_mode() { 5 } else { 20 })
    }
    fn depth(&self) -> usize {
        if self.summary {
            0
        } else if let Some(depth) = self.depth {
            depth
        } else if self.tree {
            3
        } else if self.recursive_view() {
            usize::MAX
        } else {
            1
        }
    }
    fn size(&self, bytes: u64) -> String {
        if self.bytes {
            bytes.to_string()
        } else {
            scan::bytes(bytes)
        }
    }
    fn compare(&self, left: Stats, right: Stats) -> Ordering {
        let order = match self.sort {
            Sort::Size => right.bytes.cmp(&left.bytes),
            Sort::Count => right.files.cmp(&left.files),
            Sort::Modified => right.modified.cmp(&left.modified),
        };
        if self.reverse { order.reverse() } else { order }
    }
    fn rank<T>(&self, rows: &mut Vec<T>, compare: impl Fn(&T, &T) -> Ordering) {
        let top = self.top();
        if top > 0 && rows.len() > top {
            rows.select_nth_unstable_by(top, &compare);
            rows.truncate(top);
        }
        rows.sort_unstable_by(compare);
    }
    fn rank_ids(&self, t: &Tree, ids: &mut Vec<Id>) {
        self.rank(ids, |&a, &b| {
            self.compare(Stats::node(t, a), Stats::node(t, b))
                .then_with(|| t.node(a).name.cmp(&t.node(b).name))
                .then_with(|| a.cmp(&b))
        });
    }
}

#[derive(Default, Clone, Copy)]
struct Stats {
    bytes: u64,
    files: u64,
    folders: u64,
    modified: (u64, u32),
}
impl Stats {
    fn node(t: &Tree, id: Id) -> Self {
        let node = t.node(id);
        let (files, folders) = t.counts(id);
        Self {
            bytes: node.size,
            files,
            folders,
            modified: (node.modified, node.modified_nanos),
        }
    }
}

struct Row {
    name: String,
    kind: &'static str,
    stats: Stats,
    hint: Hint,
    partial: bool,
}

// A bounded depth only limits the list of results. All deeper file sizes
// must still contribute to their parent folder totals.
fn visit(t: &Tree, depth: usize, mut f: impl FnMut(Id)) {
    if depth == 0 {
        return;
    }
    if depth == usize::MAX {
        for (id, _) in t.iter() {
            if id != 0 {
                f(id)
            }
        }
        return;
    }
    let mut stack = vec![t.children(0).iter()];
    while let Some(items) = stack.last_mut() {
        let Some(&id) = items.next() else {
            stack.pop();
            continue;
        };
        f(id);
        if stack.len() < depth && t.node(id).is_dir() {
            stack.push(t.children(id).iter());
        }
    }
}

// Only the retained IDs are expanded into paths, even in unlimited mode.
fn rows<'a>(args: &Args, t: &'a Tree) -> (usize, Box<dyn Iterator<Item = Row> + 'a>) {
    let depth = args.depth();
    if args.extensions {
        let mut groups: HashMap<String, Stats> = HashMap::new();
        visit(t, depth, |id| {
            let n = t.node(id);
            if n.is_dir() {
                return;
            }
            let ext = Path::new(&*n.name)
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            let group = groups.entry(ext).or_default();
            group.bytes = group.bytes.saturating_add(n.size);
            group.files += 1;
            group.modified = group.modified.max((n.modified, n.modified_nanos));
        });
        let mut groups: Vec<_> = groups
            .into_iter()
            .filter(|(_, s)| s.bytes >= args.min_size)
            .collect();
        let count = groups.len();
        args.rank(&mut groups, |(a, x), (b, y)| {
            args.compare(*x, *y).then_with(|| a.cmp(b))
        });
        return (
            count,
            Box::new(groups.into_iter().map(|(name, stats)| Row {
                name,
                kind: "extension",
                stats,
                hint: Hint::None,
                partial: t.skipped > 0,
            })),
        );
    }
    let mut ids = Vec::new();
    let mut collect = |id| {
        let n = t.node(id);
        if n.size >= args.min_size
            && (!args.files || !n.is_dir())
            && (!args.dirs || n.is_dir())
            && (!args.worktrees || n.hint == Hint::Worktree)
            && (!args.cleanup || (n.hint != Hint::None && n.size > 0))
        {
            ids.push(id);
        }
    };
    if depth == usize::MAX && (args.cleanup || args.worktrees) {
        let candidates = if args.cleanup {
            &t.candidates
        } else {
            &t.worktrees
        };
        candidates.iter().copied().for_each(collect);
    } else {
        if args.worktrees && depth > 0 {
            collect(0)
        }
        visit(t, depth, collect);
    }
    let count = ids.len();
    args.rank_ids(t, &mut ids);
    (
        count,
        Box::new(ids.into_iter().map(|id| {
            let n = t.node(id);
            Row {
                name: t.path(id).to_string_lossy().into_owned(),
                kind: if n.is_dir() { "directory" } else { "file" },
                stats: Stats::node(t, id),
                hint: n.hint,
                partial: t.incomplete(id),
            }
        })),
    )
}

// Escape control characters in file names, including terminal escape codes.
fn printable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.extend(c.escape_default())
        } else {
            out.push(c)
        }
    }
    out
}
fn header(out: &mut impl Write, args: &Args) -> io::Result<()> {
    let bar = if args.no_bars { "" } else { "  Share       " };
    let date = if matches!(args.sort, Sort::Modified) {
        "  Modified              "
    } else {
        ""
    };
    writeln!(
        out,
        "{:>14}  {:>6}  {:>10}{bar}{date}  {}",
        if args.bytes { "Bytes" } else { "Size" },
        "Root %",
        "Files",
        if args.tree_mode() {
            "Tree"
        } else if args.extensions {
            "Kind       Extension"
        } else {
            "Kind       Path"
        }
    )?;
    Ok(())
}

fn metrics(out: &mut impl Write, args: &Args, stats: Stats, share: f64) -> io::Result<()> {
    write!(
        out,
        "{:>14}  {:>5.1}%  {:>10}",
        args.size(stats.bytes),
        share,
        stats.files
    )?;
    if !args.no_bars {
        let ticks = (share * 0.12).round().clamp(0.0, 12.0) as usize;
        write!(out, "  {:<12}", "#".repeat(ticks))?;
    }
    if matches!(args.sort, Sort::Modified) {
        write!(out, "  {:<22}", scan::date(stats.modified.0))?
    }
    Ok(())
}

// Rank only inside visible folders. Store IDs rather than duplicating paths.
fn tree_children(t: &Tree, parent: Id, args: &Args) -> (std::vec::IntoIter<Id>, usize) {
    let mut ids: Vec<_> = t
        .children(parent)
        .iter()
        .copied()
        .filter(|&id| {
            let n = t.node(id);
            n.size >= args.min_size && (!args.dirs || n.is_dir())
        })
        .collect();
    let count = ids.len();
    args.rank_ids(t, &mut ids);
    let more = count - ids.len();
    (ids.into_iter(), more)
}

fn tree_report(out: &mut impl Write, args: &Args, t: &Tree) -> io::Result<()> {
    let depth = args.depth();
    if depth == 0 {
        return Ok(());
    }
    let (first, more) = tree_children(t, 0, args);
    if first.len() == 0 {
        return writeln!(out, "  No matching items");
    }
    let limit = match args.top() {
        0 => "all matches".to_owned(),
        n => format!("up to {n} per folder"),
    };
    write!(out, "  Tree  •  depth {depth}  •  {limit}")?;
    if more > 0 {
        write!(out, "  •  {more} more at root")?;
    }
    writeln!(out)?;
    header(out, args)?;
    let total = t.node(0).size.max(1) as f64;
    let mut stack = vec![first];
    while let Some(siblings) = stack.last_mut() {
        let Some(id) = siblings.next() else {
            stack.pop();
            continue;
        };
        let last = siblings.len() == 0;
        let node = t.node(id);
        metrics(
            out,
            args,
            Stats::node(t, id),
            100.0 * node.size as f64 / total,
        )?;
        write!(out, "  ")?;
        for level in &stack[..stack.len() - 1] {
            write!(out, "{}", if level.len() == 0 { "    " } else { "│   " })?;
        }
        write!(
            out,
            "{}{}",
            if last { "└── " } else { "├── " },
            printable(&node.name.to_string_lossy())
        )?;
        if node.is_dir() {
            write!(out, "/")?;
        }
        if t.incomplete(id) {
            write!(out, "  [partial]")?;
        }
        if stack.len() < depth && node.is_dir() {
            let (children, more) = tree_children(t, id, args);
            if more > 0 {
                write!(out, "  [+{more} more]")?;
            }
            if children.len() > 0 {
                stack.push(children);
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

fn report(out: &mut impl Write, args: &Args, t: &Tree) -> io::Result<()> {
    let root = t.root.to_string_lossy();
    let total = t.node(0).size;
    let (files, folders) = t.counts(0);
    if !args.json {
        let size = if args.bytes {
            format!("{total} B")
        } else {
            scan::bytes(total)
        };
        write!(
            out,
            "{}  {size} logical  {files} files  {folders} folders  {:.2}s",
            printable(&root),
            t.elapsed.as_secs_f64()
        )?;
        if let Some((free, volume)) = t.space
            && volume != 0
        {
            write!(
                out,
                "  {:.1}% free on volume",
                100. * free as f64 / volume as f64
            )?;
        }
        writeln!(out)?;
        if t.skipped > 0 || t.links > 0 || t.excluded > 0 {
            writeln!(
                out,
                "  {} unreadable  {} links/special  {} excluded",
                t.skipped, t.links, t.excluded
            )?;
            for error in &t.errors {
                writeln!(out, "  ! {}", printable(error))?
            }
        }
        if args.tree_mode() {
            return tree_report(out, args, t);
        }
    }
    let (matches, rows) = rows(args, t);
    if args.json {
        let summary = json!({
            "bytes":total, "files":files,"folders":folders, "matches":matches,
            "partial":t.skipped>0, "skipped":t.skipped, "links":t.links,
            "excluded":t.excluded,"errors":t.errors,"elapsed_ms":t.elapsed.as_millis(),
            "available_bytes":t.space.map(|v|v.0),"volume_bytes":t.space.map(|v|v.1)
        });
        write!(
            out,
            "{{\"root\":{},\"summary\":{},\"entries\":[",
            json!(root),
            summary
        )?;
    } else {
        if args.depth() > 0 {
            let shown = if args.top() == 0 {
                matches
            } else {
                matches.min(args.top())
            };
            writeln!(out, "  {shown} of {matches} matches")?;
        }
        if matches > 0 {
            header(out, args)?;
        }
    }
    for (index, row) in rows.enumerate() {
        let stats = row.stats;
        let share = 100.0 * stats.bytes as f64 / total.max(1) as f64;
        let ext = row.kind == "extension";
        if args.json {
            if index != 0 {
                write!(out, ",")?
            }
            let value = json!({
                "kind":row.kind,"path":(!ext).then_some(&row.name),"extension":ext.then_some(&row.name),
                "bytes":stats.bytes,"files":stats.files,"folders":stats.folders,"percent":share,
                "modified_unix":(stats.modified.0!=0).then_some(stats.modified.0),
                "hint":(row.hint!=Hint::None).then(||row.hint.label()),
                "reason":(row.hint!=Hint::None).then(||row.hint.reason()),"partial":row.partial
            });
            serde_json::to_writer(&mut *out, &value)?;
        } else {
            metrics(out, args, stats, share)?;
            let label = if ext && row.name.is_empty() {
                "(no extension)".into()
            } else {
                printable(&row.name)
            };
            write!(out, "  {:<9}  {label}", row.kind)?;
            if row.partial {
                write!(out, "  [partial]")?
            }
            if args.cleanup || args.worktrees {
                write!(out, "  [{}] {}", row.hint.label(), row.hint.reason())?
            }
            writeln!(out)?;
        }
    }
    if args.json {
        write!(out, "]}}")?
    }
    Ok(())
}
fn scan_root(path: &Path, options: &ScanOptions, progress: bool) -> Result<Tree, String> {
    let ctl = Control::default();
    if !progress {
        return scan::scan_with(path, &ctl, options);
    }
    thread::scope(|scope| {
        let (stop, rx) = mpsc::channel::<()>();
        let p = &ctl.progress;
        scope.spawn(move || {
            let start = Instant::now();
            let mut shown = false;
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                rx.recv_timeout(Duration::from_millis(200))
            {
                let Ok(snapshot) = p.try_lock() else { continue };
                let estimate = snapshot.estimate * 100.;
                let (read, seen, files, size) = (
                    snapshot.processed,
                    snapshot.dirs + 1,
                    snapshot.files,
                    snapshot.bytes,
                );
                drop(snapshot);
                let _ = write!(
                    io::stderr(),
                    "\r{:>6.1}s  ~{estimate:>2.0}%  {read}/{seen} folders read  {files} files  {:<12}",
                    start.elapsed().as_secs_f32(),
                    scan::bytes(size)
                );
                shown = true;
            }
            if shown {
                let _ = write!(io::stderr(), "\r{:80}\r", "");
            }
        });
        let result = scan::scan_with(path, &ctl, options);
        drop(stop);
        result
    })
}

fn run(args: &Args, out: &mut impl Write) -> io::Result<u8> {
    let threads = args.threads.map(usize::from).unwrap_or_else(|| {
        thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(12)
    });
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .map_err(io::Error::other)?;
    let mut globs = GlobSetBuilder::new();
    for pattern in &args.exclude {
        globs.add(pattern.clone());
    }
    let options = ScanOptions {
        exclude: globs.build().map_err(io::Error::other)?,
        one_file_system: args.one_file_system,
    };
    let progress = !args.json && !args.no_progress && io::stderr().is_terminal();
    let mut failed = Vec::new();
    let mut partial = false;
    let mut first = true;
    if args.json {
        write!(out, "{{\"schema_version\":1,\"reports\":[")?
    }
    for input in &args.paths {
        // Match the desktop convention for drive letters without a slash.
        #[cfg(windows)]
        let input = &{
            let mut path = input.as_os_str().to_owned();
            if matches!(path.as_encoded_bytes(),[letter,b':'] if letter.is_ascii_alphabetic()) {
                path.push("\\")
            }
            PathBuf::from(path)
        };
        match scan_root(input, &options, progress) {
            Ok(tree) => {
                if !first {
                    write!(out, "{}", if args.json { "," } else { "\n" })?
                }
                first = false;
                partial |= tree.skipped > 0;
                report(out, args, &tree)?;
                out.flush()?;
            }
            Err(reason) => {
                let path = input.to_string_lossy();
                if !args.json {
                    let _ = writeln!(io::stderr(), "{}: {}", printable(&path), printable(&reason));
                }
                failed.push(json!({"path":path,"message":reason}));
            }
        }
    }
    if args.json {
        writeln!(out, "],\"errors\":{}}}", json!(failed))?
    }
    out.flush()?;
    Ok(if !failed.is_empty() {
        1
    } else if partial {
        3
    } else {
        0
    })
}
fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args, &mut io::BufWriter::new(io::stdout().lock())) {
        Ok(n) => ExitCode::from(n),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "diskmiser-cli: {e}");
            ExitCode::FAILURE
        }
    }
}
