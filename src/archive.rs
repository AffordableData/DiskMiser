//! Stream to a sibling temporary file. Publish only after decoding and
//! comparing every entry with the source, including the ZIP CRC at EOF.
use crate::{
    actions,
    scan::{self, Id, Node, Tree},
};
use chrono::{Datelike, Timelike};
use rayon::prelude::*;
use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufReader, BufWriter, Cursor, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Preparing,
    Creating,
    Finishing,
    Verifying,
    Rechecking,
    Recycling,
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub files: AtomicU64,
    pub total_files: AtomicU64,
    pub cancel: AtomicBool,
    pub phase: Mutex<Stage>,
    pub temp_path: std::sync::Arc<Mutex<Option<PathBuf>>>,
}

impl Progress {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Relaxed) {
            return Err(io::Error::other("Archive canceled. Source kept."));
        }
        Ok(())
    }
    fn begin(&self, stage: Stage) -> io::Result<()> {
        *self.phase.lock().unwrap() = stage;
        self.check()
    }
}

pub fn destination(src: &Path) -> Result<PathBuf, String> {
    let mut name = src
        .file_name()
        .ok_or("A drive cannot be archived in place.")?
        .to_os_string();
    name.push(".zip");
    Ok(src.with_file_name(name))
}

fn entry_name(relative: &Path, directory: bool) -> io::Result<String> {
    let invalid = || {
        io::Error::other(format!(
            "Cannot safely represent {} in a ZIP.",
            relative.display()
        ))
    };
    let mut parts = Vec::new();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        let name = name.to_str().ok_or_else(invalid)?;
        let device = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.ends_with(['.', ' '])
            || name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            || name.chars().any(char::is_control)
            || matches!(device.as_str(), "NUL" | "AUX" | "PRN" | "CON")
            || matches!(
                device.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
        {
            return Err(invalid());
        }
        parts.push(name);
    }
    let mut name = parts.join("/");
    if name.is_empty() || name.len() >= u16::MAX as usize {
        return Err(invalid());
    }
    if directory {
        name.push('/');
    }
    Ok(name)
}

fn unchanged(n: &Node, path: &Path, meta: &Metadata) -> io::Result<()> {
    if scan::link(meta)
        || (n.is_dir() && !meta.is_dir())
        // Windows can cache a stale folder timestamp in its parent index.
        // For directories visit() checks the actual full child set instead.
        || (!n.is_dir() && (!meta.is_file() || n.size != meta.len()
            || scan::modified(meta) != n.modified
            || scan::subsec(meta) != n.modified_nanos))
    {
        return Err(io::Error::other(format!(
            "{} changed since the scan. Refresh and try again.",
            path.display()
        )));
    }
    Ok(())
}

fn open_source(n: &Node, path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    unchanged(n, path, &file.metadata()?)?;
    Ok(file)
}

// Compare the actual directory listing to the scan, including entries the
// scanner intentionally skipped. No link or inaccessible item is silently lost.
fn visit<'a>(
    t: &'a Tree,
    id: Id,
    progress: &Progress,
    mut process: impl FnMut(&'a Node, &Path, String, &Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let src = t.path(id);
    let base = src
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent folder."))?;
    let mut stack = vec![id];
    while let Some(i) = stack.pop() {
        progress.check()?;
        let path = t.path(i);
        let n = t.node(i);
        let meta = fs::symlink_metadata(&path)?;
        unchanged(n, &path, &meta)?;
        if dunce::canonicalize(&path)? != path {
            return Err(io::Error::other(format!(
                "{} resolves to another location.",
                path.display()
            )));
        }
        let rel = path.strip_prefix(base).map_err(io::Error::other)?;
        let member = entry_name(rel, n.is_dir())?;
        if n.is_dir() {
            let mut children: HashSet<_> = t
                .children(i)
                .iter()
                .map(|&c| t.node(c).name.as_ref())
                .collect();
            for entry in fs::read_dir(&path)? {
                progress.check()?;
                let entry = entry?;
                if !children.remove(entry.file_name().as_os_str()) {
                    return Err(io::Error::other(format!(
                        "{} is a new or skipped entry. Links and special files cannot be archived.",
                        entry.path().display()
                    )));
                }
            }
            if !children.is_empty() {
                return Err(io::Error::other(format!(
                    "{} changed since the scan.",
                    path.display()
                )));
            }
            stack.extend(t.children(i).iter().rev());
        }
        process(n, &path, member, &meta)
            .map_err(|e| io::Error::other(format!("{} — {e}", path.display())))?;
    }
    Ok(())
}

fn options(meta: &Metadata) -> SimpleFileOptions {
    let mut opts = SimpleFileOptions::default();
    if let Ok(time) = meta.modified() {
        let dt = chrono::DateTime::<chrono::Local>::from(time);
        if let Ok(zip_time) = zip::DateTime::from_date_and_time(
            dt.year() as u16,
            dt.month() as u8,
            dt.day() as u8,
            dt.hour() as u8,
            dt.minute() as u8,
            dt.second() as u8,
        ) {
            opts = opts.last_modified_time(zip_time)
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        opts = opts.unix_permissions(meta.permissions().mode());
    }
    opts
}

/// Both modes produce standard ZIPs and verify every entry before publication.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Compression {
    #[default]
    Fast,
    CompressAll,
}

impl Compression {
    fn method(self, path: &Path) -> CompressionMethod {
        // An extension is only a speed hint. Stored files still get a CRC and
        // byte comparison, and every byte including nested ZIPs is preserved.
        const PACKED: &[&str] = &[
            "zip", "7z", "rar", "gz", "bz2", "xz", "zst", "lz4", "jar", "docx", "xlsx", "pptx",
            "png", "jpg", "jpeg", "webp", "heic", "mp3", "mp4", "mkv", "webm", "flac",
        ];
        if self == Self::Fast
            && path
                .extension()
                .is_some_and(|ext| PACKED.iter().any(|name| ext.eq_ignore_ascii_case(name)))
        {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        }
    }
}

// Cap the sum of input lengths per batch. Files beyond the streaming
// threshold bypass memory staging, including multi-gigabyte ZIP64 members.
const MAX_BATCH_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BATCH_ITEMS: usize = 256;
const STREAM_ABOVE: u64 = 2 * 1024 * 1024;

struct Member<'a> {
    node: &'a Node,
    path: PathBuf,
    name: String,
    options: SimpleFileOptions,
}

impl Member<'_> {
    fn encode<W: Write + Seek>(
        &self,
        zip: &mut ZipWriter<W>,
        p: &Progress,
        buf: &mut [u8],
    ) -> io::Result<()> {
        p.check()?;
        let n = self.node;
        if n.is_dir() {
            zip.add_directory(self.name.as_str(), self.options)?;
            return Ok(());
        }
        let mut file = open_source(n, &self.path)?;
        zip.start_file(self.name.as_str(), self.options)?;
        let mut left = n.size;
        while left > 0 {
            p.check()?;
            let count = left.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..count])?;
            zip.write_all(&buf[..count])?;
            left -= count as u64;
            p.done.fetch_add(count as u64, Relaxed);
        }
        unchanged(n, &self.path, &file.metadata()?)?;
        p.files.fetch_add(1, Relaxed);
        Ok(())
    }
}

fn flush_batch<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    pending: &[Member<'_>],
    p: &Progress,
    buf: &mut [u8],
) -> io::Result<()> {
    if pending.len() < 2 {
        for item in pending {
            item.encode(zip, p, buf)?;
        }
        return Ok(());
    }
    // Rayon indexed chunks retain traversal order. Only the final writer
    // touches the destination. Each worker owns a small in-memory ZIP.
    let workers = rayon::current_num_threads().clamp(1, 12);
    let parts = pending
        .par_chunks(pending.len().div_ceil(workers))
        .map(|chunk| -> io::Result<_> {
            let mut scratch = vec![0; 128 * 1024];
            let mut part = ZipWriter::new(Cursor::new(Vec::new()));
            for item in chunk {
                item.encode(&mut part, p, &mut scratch)
                    .map_err(|e| io::Error::other(format!("{} — {e}", item.path.display())))?;
            }
            Ok(part.finish_into_readable()?)
        })
        .collect::<io::Result<Vec<_>>>()?;
    for mut part in parts {
        for i in 0..part.len() {
            p.check()?;
            let member = part.by_index_raw(i)?;
            if member.is_dir() {
                zip.add_directory(member.name(), member.options())?;
            } else {
                // Write a new header at the actual output offset (possibly
                // ZIP64), copying the already-compressed data without encoding again.
                zip.raw_copy_file(member)?;
            }
        }
    }
    Ok(())
}

fn write_and_verify(
    t: &Tree,
    id: Id,
    temp: &mut tempfile::NamedTempFile,
    mode: Compression,
    p: &Progress,
) -> io::Result<()> {
    p.begin(Stage::Creating)?;
    let mut buf = vec![0; 256 * 1024];
    let mut zip = ZipWriter::new(BufWriter::with_capacity(512 * 1024, temp.as_file_mut()));
    let mut pending = Vec::new();
    let mut staged = 0u64;
    visit(t, id, p, |n, path, name, meta| {
        let mut opts = options(meta);
        let size = if n.is_dir() { 0 } else { n.size };
        if !n.is_dir() {
            let method = mode.method(path);
            opts = opts
                .compression_method(method)
                .large_file(size >= 4_000_000_000);
            if method == CompressionMethod::Deflated {
                opts = opts.compression_level(Some(3))
            }
        }
        let item = Member {
            node: n,
            path: path.to_owned(),
            name,
            options: opts,
        };
        if pending.len() == MAX_BATCH_ITEMS
            || size > STREAM_ABOVE
            || staged.saturating_add(size) > MAX_BATCH_BYTES
        {
            flush_batch(&mut zip, &pending, p, &mut buf)?;
            pending.clear();
            staged = 0;
        }
        if size > STREAM_ABOVE {
            return item.encode(&mut zip, p, &mut buf);
        }
        staged += size;
        pending.push(item);
        Ok(())
    })?;
    flush_batch(&mut zip, &pending, p, &mut buf)?;
    p.begin(Stage::Finishing)?;
    zip.finish()?.flush()?;
    temp.as_file().sync_all()?;
    p.begin(Stage::Verifying)?;
    let mut zip = ZipArchive::new(BufReader::new(temp.reopen()?))?;
    let mut decoded = vec![0; buf.len()];
    let mut index = 0;
    visit(t, id, p, |n, path, name, _| {
        let mut entry = zip.by_index(index)?;
        index += 1;
        if entry.name() != name
            || entry.is_dir() != n.is_dir()
            || entry.size() != if n.is_dir() { 0 } else { n.size }
        {
            return Err(io::Error::other("Archive entry does not match source."));
        }
        if !n.is_dir() {
            let mut file = open_source(n, path)?;
            loop {
                p.check()?;
                let read = file.read(&mut buf)?;
                if read == 0 {
                    break;
                }
                entry.read_exact(&mut decoded[..read])?;
                if decoded[..read] != buf[..read] {
                    return Err(io::Error::other("Archive contents differ from source."));
                }
                p.done.fetch_add(read as u64, Relaxed);
            }
            unchanged(n, path, &file.metadata()?)?;
            p.files.fetch_add(1, Relaxed);
        }
        // zip checks the CRC upon the final read that returns EOF.
        if entry.read(&mut buf[..1])? != 0 {
            return Err(io::Error::other("Extra data in archive."));
        }
        Ok(())
    })?;
    if index != zip.len() {
        return Err(io::Error::other("Unexpected extra archive entries."));
    }
    p.check()
}

/// The caller obtains explicit confirmation for recycling. No path in this
/// module permanently deletes the source or replaces an existing archive.
pub fn create(t: &Tree, id: Id, recycle: bool, progress: &Progress) -> Result<String, String> {
    create_in_mode(t, id, recycle, Compression::Fast, progress)
}

pub fn create_in_mode(
    t: &Tree,
    id: Id,
    recycle: bool,
    mode: Compression,
    progress: &Progress,
) -> Result<String, String> {
    create_with(t, id, recycle, mode, progress, |path| {
        trash::delete(path).map_err(|e| e.to_string())
    })
}

fn create_with(
    t: &Tree,
    id: Id,
    recycle: bool,
    mode: Compression,
    progress: &Progress,
    send_to_trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<String, String> {
    if id == 0 || t.incomplete(id) {
        return Err("Choose a fully scanned item below the scan root.".into());
    }
    if recycle && let Some(reason) = actions::archive_recycle_blocked(t, id) {
        return Err(reason.into());
    }
    let src = t.path(id);
    let dest = destination(&src)?;
    let parent = src.parent().ok_or("No archive destination.")?;
    match fs::symlink_metadata(&dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
        Ok(_) => {
            return Err(format!(
                "{} already exists. Choose a different name for the existing file.",
                dest.display()
            ));
        }
    }
    progress
        .total
        .store(t.node(id).size.saturating_mul(2), Relaxed);
    progress.done.store(0, Relaxed);
    progress.files.store(0, Relaxed);
    progress
        .total_files
        .store(t.counts(id).0.saturating_mul(2), Relaxed);
    progress.check().map_err(|e| e.to_string())?;
    if dunce::canonicalize(parent).map_err(|e| e.to_string())? != parent {
        return Err("The parent folder changed. Refresh and retry.".into());
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".diskmiser-")
        .tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    *progress.temp_path.lock().unwrap() = Some(temp.path().to_owned());
    write_and_verify(t, id, &mut temp, mode, progress)
        .map_err(|e| format!("Archive not published. {e}"))?;
    let output = temp
        .persist_noclobber(&dest)
        .map_err(|e| format!("Could not publish ZIP. Source kept. {}", e.error))?;
    let saved = match output.metadata() {
        Ok(meta) => {
            let input = t.node(id).size;
            let savings = if input > meta.len() {
                format!("{} smaller", scan::bytes(input - meta.len()))
            } else {
                "No space saved".into()
            };
            format!(
                "Verified ZIP created at {}  •  {} source → {} ZIP  •  {savings}",
                dest.display(),
                scan::bytes(input),
                scan::bytes(meta.len())
            )
        }
        Err(_) => format!("Verified ZIP created at {}", dest.display()),
    };
    if recycle {
        let final_check = || -> io::Result<PathBuf> {
            progress.begin(Stage::Rechecking)?;
            let expected = output.metadata()?;
            let path = actions::verify_archived_source(t, id).map_err(io::Error::other)?;
            // Check the full listing last, including anything the scanner skips.
            visit(t, id, progress, |_, _, _, _| Ok(()))?;
            let current = fs::symlink_metadata(&dest)?;
            if scan::link(&current)
                || !current.is_file()
                || current.len() != expected.len()
                || current.modified()? != expected.modified()?
            {
                return Err(io::Error::other("Archive changed after verification."));
            }
            progress.check()?;
            Ok(path)
        };
        let path = final_check().map_err(|e| format!("{saved}. Source kept. {e}"))?;
        progress
            .begin(Stage::Recycling)
            .map_err(|e| format!("{saved}. {e}"))?;
        send_to_trash(&path).map_err(|e| format!("{saved}. Could not recycle original. {e}"))?;
        return Ok(format!("{saved}. Original sent to trash."));
    }
    Ok(format!("{saved}. Original kept."))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn load(dir: &tempfile::TempDir) -> Tree {
        scan::scan(dir.path(), &Default::default()).unwrap()
    }
    #[test]
    fn streaming_and_batched_members_round_trip_in_both_modes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("set");
        fs::create_dir(&dir).unwrap();
        for i in 0..MAX_BATCH_ITEMS + 11 {
            fs::write(dir.join(format!("item-{i}.pdf")), format!("file {i}")).unwrap();
        }
        fs::write(dir.join("nested.ZIP"), b"arbitrary bytes").unwrap();
        let large = vec![123; STREAM_ABOVE as usize + 1];
        fs::write(dir.join("stream.zip"), &large).unwrap();
        fs::write(dir.join("stream.pdf"), &large).unwrap();
        let tree = load(&temp);
        let id = tree.children(0)[0];
        let dst = temp.path().join("set.zip");
        for mode in [Compression::Fast, Compression::CompressAll] {
            let p = Progress::default();
            create_in_mode(&tree, id, false, mode, &p).unwrap();
            assert_eq!(p.files.load(Relaxed), tree.counts(id).0 * 2);
            assert_eq!(p.done.load(Relaxed), tree.node(id).size * 2);
            let mut archive = ZipArchive::new(File::open(&dst).unwrap()).unwrap();
            assert_eq!(archive.len(), MAX_BATCH_ITEMS + 15);
            for i in 0..archive.len() {
                let mut member = archive.by_index(i).unwrap();
                if member.is_dir() {
                    continue;
                }
                let expected = if mode == Compression::Fast
                    && member.name().to_ascii_lowercase().ends_with(".zip")
                {
                    CompressionMethod::Stored
                } else {
                    CompressionMethod::Deflated
                };
                assert_eq!(member.compression(), expected);
                let mut data = Vec::new();
                member.read_to_end(&mut data).unwrap();
                assert_eq!(data, fs::read(temp.path().join(member.name())).unwrap());
            }
            drop(archive);
            fs::remove_file(&dst).unwrap();
        }
    }

    // A virtual prefix lets us exercise ZIP64 offsets and entry counts
    // together, without allocating or writing a 4 GiB test file.
    #[test]
    fn parallel_output_supports_zip64_offsets_and_counts() {
        const PREFIX: u64 = 1 << 32;
        struct Tail(Cursor<Vec<u8>>);
        impl Read for Tail {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0.read(bytes)
            }
        }
        impl Write for Tail {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Seek for Tail {
            fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
                let local = match pos {
                    io::SeekFrom::Start(n) => io::SeekFrom::Start(
                        n.checked_sub(PREFIX)
                            .ok_or_else(|| io::Error::other("seek into prefix"))?,
                    ),
                    _ => pos,
                };
                self.0.seek(local).map(|n| PREFIX + n)
            }
        }
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("sample"), b"original").unwrap();
        let t = load(&temp);
        let id = t.children(0)[0];
        let mut zip = ZipWriter::new(Tail(Cursor::new(Vec::new())));
        for i in 0..u16::MAX {
            zip.add_directory(format!("d{i}"), SimpleFileOptions::default())
                .unwrap();
        }
        let batch = ["first", "last"].map(|name| Member {
            node: t.node(id),
            path: t.path(id),
            name: name.to_owned(),
            options: SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        });
        flush_batch(&mut zip, &batch, &Progress::default(), &mut [0; 64]).unwrap();
        let mut archive = ZipArchive::new(zip.finish().unwrap()).unwrap();
        assert_eq!(archive.len(), 65537);
        for name in ["first", "last"] {
            let mut input = archive.by_name(name).unwrap();
            assert!(input.header_start() > PREFIX);
            let mut text = String::new();
            input.read_to_string(&mut text).unwrap();
            assert_eq!(text, "original");
        }
    }
    #[test]
    fn directory_round_trip_includes_empty_directories_and_unicode() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("my folder");
        fs::create_dir_all(dir.join("empty")).unwrap();
        fs::create_dir(dir.join("nested")).unwrap();
        let bytes = vec![17; 600_012];
        fs::write(dir.join("nested/λ.txt"), &bytes).unwrap();
        fs::write(dir.join("zero"), b"").unwrap();
        let tree = load(&temp);
        let p = Progress::default();
        create(&tree, tree.children(0)[0], false, &p).unwrap();
        assert_eq!(p.total.load(Relaxed), bytes.len() as u64 * 2);
        assert_eq!(p.done.load(Relaxed), p.total.load(Relaxed));
        let mut zip =
            ZipArchive::new(File::open(temp.path().join("my folder.zip")).unwrap()).unwrap();
        assert_eq!(zip.len(), 5);
        assert!(zip.by_name("my folder/empty/").unwrap().is_dir());
        assert_eq!(zip.by_name("my folder/zero").unwrap().size(), 0);
        let mut output = Vec::new();
        zip.by_name("my folder/nested/λ.txt")
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        assert_eq!(output, bytes);
        assert_eq!(fs::read(dir.join("nested/λ.txt")).unwrap(), bytes);
    }
    #[test]
    fn optional_recycling_only_runs_after_publication() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("fixture");
        fs::write(&src, b"fixture bytes").unwrap();
        let tree = load(&temp);
        let id = tree.children(0)[0];
        let dst = destination(&src).unwrap();
        create_with(
            &tree,
            id,
            true,
            Compression::Fast,
            &Progress::default(),
            |path| {
                let mut archive = ZipArchive::new(File::open(&dst).unwrap()).unwrap();
                let mut bytes = vec![];
                archive
                    .by_name("fixture")
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes, fs::read(path).unwrap());
                // Simulate a recycle operation entirely inside the test directory.
                fs::rename(path, temp.path().join("temporary-trash")).map_err(|e| e.to_string())
            },
        )
        .unwrap();
        assert!(!src.exists());
        assert!(dst.exists());
        assert_eq!(
            fs::read(temp.path().join("temporary-trash")).unwrap(),
            b"fixture bytes"
        );
    }
    #[test]
    fn file_zip_never_clobbers_and_cancel_is_safe() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("report.txt");
        fs::write(&src, b"keep me").unwrap();
        let tree = load(&temp);
        let id = tree.children(0)[0];
        let p = Progress::default();
        p.cancel.store(true, Relaxed);
        assert!(create(&tree, id, false, &p).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        p.cancel.store(false, Relaxed);
        create(&tree, id, false, &p).unwrap();
        let dst = temp.path().join("report.txt.zip");
        let zip = fs::read(&dst).unwrap();
        assert!(create(&tree, id, false, &p).is_err());
        assert_eq!(fs::read(dst).unwrap(), zip);
        assert_eq!(fs::read(src).unwrap(), b"keep me");
    }
    #[test]
    fn stale_nested_file_blocks_publication_and_temporary_file_is_removed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("data");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("input"), b"old").unwrap();
        let tree = load(&temp);
        fs::write(dir.join("input"), b"replacement").unwrap();
        assert!(create(&tree, tree.children(0)[0], false, &Progress::default()).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        assert_eq!(fs::read(dir.join("input")).unwrap(), b"replacement");
    }
    #[test]
    fn nested_repository_can_only_be_recycled_after_verified_zip() {
        let temp = tempfile::tempdir().unwrap();
        let git = temp.path().join("collection/project/.git");
        fs::create_dir_all(git.join("objects")).unwrap();
        fs::write(git.join("HEAD"), b"ref: refs/heads/main").unwrap();
        let tree = load(&temp);
        let id = tree.children(0)[0];
        assert!(actions::blocked(&tree, id).is_some());
        assert!(actions::verify(&tree, id).is_err());
        assert!(actions::archive_recycle_blocked(&tree, tree.search(".git")[0]).is_some());
        let snapshot = tree.selection(id).unwrap();
        let mut called = false;
        create_with(
            &snapshot,
            1,
            true,
            Compression::Fast,
            &Progress::default(),
            |path| {
                assert_eq!(path, tree.path(id));
                let mut zip =
                    ZipArchive::new(File::open(destination(path).unwrap()).unwrap()).unwrap();
                let mut bytes = vec![];
                zip.by_name("collection/project/.git/HEAD")
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes, fs::read(git.join("HEAD")).unwrap());
                called = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(called);
        fs::create_dir_all(git.join("worktrees/new")).unwrap();
        assert!(actions::verify_archived_source(&snapshot, 1).is_err());
    }

    #[test]
    fn linked_or_dependent_git_data_keeps_the_source() {
        for marker in [
            "file",
            "worktrees",
            "modules",
            "objects/info/alternates",
            "commondir",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let git = temp.path().join("collection/project/.git");
            if marker == "file" {
                fs::create_dir_all(git.parent().unwrap()).unwrap();
                fs::write(&git, "gitdir: elsewhere").unwrap();
            } else {
                fs::create_dir_all(git.join("objects/info")).unwrap();
                fs::write(git.join("HEAD"), b"ref: refs/heads/main").unwrap();
                fs::write(git.join(marker), b"external").unwrap();
            }
            let tree = load(&temp);
            let id = tree.children(0)[0];
            let reason = actions::archive_recycle_blocked(&tree, id).unwrap();
            assert_eq!(
                create_with(
                    &tree,
                    id,
                    true,
                    Compression::Fast,
                    &Progress::default(),
                    |_| panic!("recycling should be blocked")
                )
                .unwrap_err(),
                reason
            );
            assert!(!temp.path().join("collection.zip").exists());
            assert!(git.exists());
        }
    }

    #[test]
    fn cannot_recycle_incomplete_git_and_rejects_nonportable_members() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("project");
        fs::create_dir_all(dir.join(".git")).unwrap();
        let tree = load(&temp);
        let id = tree.children(0)[0];
        assert!(actions::blocked(&tree, id).is_some());
        assert!(create(&tree, id, true, &Progress::default()).is_err());
        create(&tree, id, false, &Progress::default()).unwrap();
        assert!(dir.join(".git").is_dir());
        for bad in [
            "../escape",
            "/absolute",
            r"..\escape",
            "nested/NUL.txt",
            "C:relative",
            "file.",
        ] {
            assert!(entry_name(Path::new(bad), false).is_err(), "{bad}");
        }
    }
    #[test]
    fn skipped_entries_are_not_silently_omitted() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("data");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("omitted"), b"do not lose").unwrap();
        let options = scan::ScanOptions {
            exclude: globset::GlobSetBuilder::new()
                .add(globset::Glob::new("omitted").unwrap())
                .build()
                .unwrap(),
            one_file_system: false,
        };
        let tree = scan::scan_with(temp.path(), &Default::default(), &options).unwrap();
        assert!(create(&tree, tree.children(0)[0], false, &Progress::default()).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
