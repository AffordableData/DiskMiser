//! Exercise the verification pass independently of creation and publication.
use super::*;
use std::collections::HashMap;
use tempfile::NamedTempFile;

fn archive(entries: &[(&str, &[u8])]) -> NamedTempFile {
    let mut temp = NamedTempFile::new().unwrap();
    let mut zip = ZipWriter::new(temp.as_file_mut());
    for &(name, bytes) in entries {
        let options = SimpleFileOptions::default();
        if name.ends_with('/') {
            zip.add_directory(name, options).unwrap();
            continue;
        }
        let method = if name.ends_with(".zip") {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        zip.start_file(name, options.compression_method(method))
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().flush().unwrap();
    temp
}

#[test]
fn verification_reads_through_crc_even_for_empty_and_stored_entries() {
    for (name, bytes) in [
        ("empty.zip", &b""[..]),
        ("data.zip", b"stored"),
        ("data.txt", b"compressed"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(name);
        fs::write(&path, bytes).unwrap();
        let tree = scan::scan(root.path(), &Default::default()).unwrap();
        let id = tree.children(0)[0];
        let mut temp = archive(&[(name, bytes)]);
        verify_zip(&tree, id, &temp, &Progress::default()).unwrap();

        // The source and encoded payload still match. Change only the central
        // directory's CRC-32 field, which zip checks on the final EOF read.
        let mut zip = ZipArchive::new(temp.reopen().unwrap()).unwrap();
        let crc = zip.by_index(0).unwrap().crc32();
        let offset = zip.central_directory_start() + 16;
        drop(zip);
        let file = temp.as_file_mut();
        file.seek(io::SeekFrom::Start(offset)).unwrap();
        file.write_all(&(crc ^ 1).to_le_bytes()).unwrap();
        assert!(
            verify_zip(&tree, id, &temp, &Progress::default()).is_err(),
            "{name}"
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn verification_rejects_misnamed_missing_extra_and_new_entries() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("set");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("original"), b"data").unwrap();
    let tree = scan::scan(root.path(), &Default::default()).unwrap();
    let id = tree.children(0)[0];
    let check = |zip: &NamedTempFile| verify_zip(&tree, id, zip, &Progress::default());
    let folder = ("set/", &b""[..]);
    let item = ("set/original", &b"data"[..]);
    let other = ("set/other", &b"data"[..]);
    let valid = archive(&[folder, item]);
    check(&valid).unwrap();
    for invalid in [
        archive(&[folder, other]),
        archive(&[folder]),
        archive(&[folder, item, other]),
        archive(&[item, folder]),
        archive(&[("set", b""), item]),
    ] {
        assert!(check(&invalid).is_err());
    }
    fs::write(dir.join("new"), b"added since scan").unwrap();
    assert!(check(&valid).is_err());
    assert_eq!(fs::read(dir.join("original")).unwrap(), b"data");
    assert_eq!(fs::read(dir.join("new")).unwrap(), b"added since scan");
}

#[test]
fn parallel_verification_checks_late_bytes_counts_and_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("mixed");
    fs::create_dir(&dir).unwrap();
    let mut files = HashMap::new();
    for i in 0..MAX_BATCH_ITEMS + 21 {
        let ext = if i % 2 == 0 { "zip" } else { "txt" };
        let name = format!("mixed/item-{i}.{ext}");
        let bytes = vec![i as u8; 8192 + i];
        fs::write(root.path().join(&name), &bytes).unwrap();
        files.insert(name, bytes);
    }
    let tree = scan::scan(root.path(), &Default::default()).unwrap();
    let id = tree.children(0)[0];
    let mut entries = vec![("mixed/", &b""[..])];
    for &child in tree.children(id) {
        let name = format!("mixed/{}", tree.node(child).name.to_str().unwrap());
        let (name, bytes) = files.get_key_value(&name).unwrap();
        entries.push((name.as_str(), bytes.as_slice()));
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let check = |zip: &NamedTempFile, p: &Progress| pool.install(|| verify_zip(&tree, id, zip, p));
    let valid = archive(&entries);
    let p = Progress::default();
    let size = tree.node(id).size;
    let count = tree.counts(id).0;
    p.total.store(size * 2, Relaxed);
    p.total_files.store(count * 2, Relaxed);
    p.done.store(size, Relaxed);
    p.files.store(count, Relaxed);
    check(&valid, &p).unwrap();
    assert_eq!(p.done.load(Relaxed), size * 2);
    assert_eq!(p.files.load(Relaxed), count * 2);
    p.cancel.store(true, Relaxed);
    assert!(check(&valid, &p).is_err());

    // A freshly written ZIP with a valid checksum and matching sizes, but
    // the final byte of the last member differs from the original.
    let (last, original) = *entries.last().unwrap();
    let mut wrong = original.to_vec();
    *wrong.last_mut().unwrap() ^= 1;
    *entries.last_mut().unwrap() = (last, &wrong);
    let mismatch = archive(&entries);
    assert!(check(&mismatch, &Progress::default()).is_err());
    assert_eq!(fs::read(root.path().join(last)).unwrap(), original);
}
