//! Share the parsed ZIP directory, but never a file position, between workers.
use super::*;
use std::{io::SeekFrom, sync::atomic::AtomicUsize};
use tempfile::NamedTempFile;

// File::try_clone shares the OS cursor. Reopen the exact temp file lazily so
// Clone is infallible and a failed open surfaces as an ordinary I/O error.
struct Input<'a> {
    temp: &'a NamedTempFile,
    pos: u64,
    reader: Option<BufReader<File>>,
}

impl Clone for Input<'_> {
    fn clone(&self) -> Self {
        Self {
            temp: self.temp,
            pos: self.pos,
            reader: None,
        }
    }
}

impl Input<'_> {
    fn reader(&mut self) -> io::Result<&mut BufReader<File>> {
        if self.reader.is_none() {
            let mut file = self.temp.reopen()?;
            if self.pos != 0 {
                file.seek(SeekFrom::Start(self.pos))?;
            }
            self.reader = Some(BufReader::with_capacity(128 * 1024, file));
        }
        Ok(self.reader.as_mut().unwrap())
    }
}

impl Read for Input<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.reader()?.read(buf)?;
        self.pos += count as u64;
        Ok(count)
    }
}

impl Seek for Input<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        // Keep read-ahead across short seeks over ZIP headers and small files.
        if let SeekFrom::Start(next) = from
            && let Ok(delta) = i64::try_from(i128::from(next) - i128::from(self.pos))
        {
            self.reader()?.seek_relative(delta)?;
            self.pos = next;
        } else if from != SeekFrom::Current(0) {
            self.pos = self.reader()?.seek(from)?;
        }
        Ok(self.pos)
    }
}

struct Worker<'a> {
    zip: ZipArchive<Input<'a>>,
    source: Vec<u8>,
    decoded: Vec<u8>,
}

struct Verification<'a> {
    tree: &'a Tree,
    base: &'a Path,
    progress: &'a Progress,
    failed: AtomicBool,
}

impl Worker<'_> {
    fn compare(
        &mut self,
        job: &Verification<'_>,
        index: usize,
        id: Id,
        path: &Path,
    ) -> io::Result<()> {
        let p = job.progress;
        p.check()?;
        let n = job.tree.node(id);
        if !n.is_dir() {
            inspect(job.tree, id, path, p)?;
        }
        let rel = path.strip_prefix(job.base).map_err(io::Error::other)?;
        let name = entry_name(rel, n.is_dir())?;
        let mut entry = self.zip.by_index(index)?;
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
                if job.failed.load(Relaxed) {
                    return Ok(()); // A sibling is returning the original error.
                }
                let read = file.read(&mut self.source)?;
                if read == 0 {
                    break;
                }
                entry.read_exact(&mut self.decoded[..read])?;
                if self.decoded[..read] != self.source[..read] {
                    return Err(io::Error::other("Archive contents differ from source."));
                }
                p.done.fetch_add(read as u64, Relaxed);
            }
            unchanged(n, path, &file.metadata()?)?;
        }
        // zip validates the CRC on the read that returns EOF, even for empty files.
        if entry.read(&mut self.source[..1])? != 0 {
            return Err(io::Error::other("Extra data in archive."));
        }
        if !n.is_dir() {
            p.files.fetch_add(1, Relaxed);
        }
        Ok(())
    }
}

pub(super) fn verify_zip(t: &Tree, id: Id, temp: &NamedTempFile, p: &Progress) -> io::Result<()> {
    p.check()?;
    let root = t.path(id);
    let job = Verification {
        tree: t,
        base: root
            .parent()
            .ok_or_else(|| io::Error::other("Missing parent folder."))?,
        progress: p,
        failed: AtomicBool::new(false),
    };
    let zip = ZipArchive::new(Input {
        temp,
        pos: 0,
        reader: None,
    })?;
    let count = rayon::current_num_threads()
        .clamp(1, 8)
        .min(t.counts(id).0.max(1) as usize);
    let mut workers: Vec<_> = (0..count)
        .map(|_| Worker {
            zip: zip.clone(),
            source: vec![0; 256 * 1024],
            decoded: vec![0; 256 * 1024],
        })
        .collect();

    // Bound the work list independently of archive size. Validate each parent
    // before dispatching its children. Keep original indices for order checks.
    let mut ids = order(t, id);
    let mut first = 0;
    let mut batch = Vec::with_capacity(4096);
    loop {
        batch.clear();
        for i in ids.by_ref().take(4096) {
            p.check()?;
            if t.node(i).is_dir() {
                inspect(t, i, &t.path(i), p)?;
            }
            batch.push(i);
        }
        if batch.is_empty() {
            break;
        }
        // Claim a new entry as soon as a worker finishes, so one large CSV
        // doesn't keep a whole group of other entries waiting behind it.
        let next = AtomicUsize::new(0);
        workers.par_iter_mut().try_for_each(|worker| {
            while !job.failed.load(Relaxed) {
                let offset = next.fetch_add(1, Relaxed);
                let Some(&i) = batch.get(offset) else { break };
                let path = t.path(i);
                if let Err(e) = worker.compare(&job, first + offset, i, &path) {
                    job.failed.store(true, Relaxed);
                    return Err(io::Error::other(format!("{} — {e}", path.display())));
                }
            }
            Ok(())
        })?;
        first += batch.len();
    }
    if first != zip.len() {
        return Err(io::Error::other("Unexpected extra archive entries."));
    }
    p.check()
}
