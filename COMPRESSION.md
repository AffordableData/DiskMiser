# Choosing a compression mode

Right-click a file or folder in DiskMiser and choose **Compress to ZIP**. The result goes next to the original. The archive needs its own space while the original still exists.

- **Fast ZIP** is the default. It compresses ordinary files, including PDFs, using DEFLATE level 3. It stores common archives, compressed media and ZIP-based Office documents without trying to compress those bytes again. The choice is based on the filename extension. All files are included.
- **Compress all files** uses DEFLATE level 3 for every file. Try it if an existing ZIP contains uncompressed data or the file extensions are misleading.

Both modes check every file against the original after writing. The overall percentage covers creation and verification. The file and byte counts apply to the current pass. Average throughput measures source bytes processed across both passes. **Move original to trash** is off by default and requires a successful verification and another source check.

For a folder full of archives or scanned documents, a new ZIP may save very little space. Check the final sizes. Trashing the source can leave both copies occupying disk space until the trash is emptied.

## Verification speed

Starting in 0.7.1, DiskMiser can check up to eight files at once. It decodes each ZIP entry, compares the contents byte for byte with the source and reads to the end to check the CRC. It also checks names, file sizes, types and folder contents. A failed check prevents publication and keeps the originals.

The table shows **verification time alone** for Fast ZIP on a Windows PC with a Samsung 980 PRO NVMe SSD. Each figure is the median of five release runs after one warm-up, using disposable synthetic files. The files were identical across versions. Each version created its own archive.

| Source | 0.7.0 | 0.7.1 | Speedup |
| --- | ---: | ---: | ---: |
| 22 CSV files, 800 MiB total | 3.425 s | 0.462 s | 7.4× |
| 3,072 small files in 384 folders, 16.1 MiB total | 0.585 s | 0.126 s | 4.6× |
| Four files stored without compression, 128 MiB total | 0.089 s | 0.038 s | 2.3× |
| One 128 MiB CSV | 0.551 s | 0.376 s | 1.5× |

One large file uses a single decoder. It benefits from the faster DEFLATE implementation. Folders with several large files can also use multiple cores. Results depend on storage speed, available cores, filesystem caching and other disk activity.

## Why the default is ZIP

The Windows comparison used a Samsung 980 PRO NVMe drive, with 16 logical processors available and up to 12 workers in DiskMiser. All runs used the same 264.13 MiB of synthetic data. The 3,086 files consisted of 3,072 small binary files with PDF extensions, seven existing DEFLATE ZIPs containing pseudorandom data and seven small JSON files. Each small binary file was 44 KiB. Two-thirds were nearly incompressible. The last quarter of each remaining file was repetitive. The seven ZIPs accounted for about half of the input bytes. The experiment measured this specific workload with warm filesystem caches. Real PDF contents, filesystem overhead and compression ratios vary.

| Tool and format | Creation | Output |
| --- | ---: | ---: |
| Windows bsdtar, tar.zst level 1 | 0.63 s | 254.29 MiB |
| DiskMiser 0.3.0, Fast ZIP | 0.85 s | 253.76 MiB |
| 7-Zip, ZIP level 1 | 0.86 s | 253.83 MiB |
| Windows bsdtar, tar.gz level 1 | 5.70 s | 253.81 MiB |
| 7-Zip, 7z level 1 | 6.01 s | 253.65 MiB |
| DiskMiser 0.2.0, ZIP | 6.25 s | 253.78 MiB |

Creation times exclude verification. DiskMiser averages come from three paired Rust release runs. The previous writer was timed in an isolated harness. The new writer used the application's archive entry point with recycling disabled. The other rows average two runs each of 7-Zip 26.06 or bsdtar 3.8.9. Each external archive's decoded payload was checked against the input separately. The comparison includes implementation differences between tools. Compression levels have different meanings across formats.

**Including full verification**, DiskMiser improved from **6.88 s to 1.40 s** on this fixture. Removing redundant compression of the seven ZIPs alone roughly halved the original write time. Tar with Zstandard had the shortest creation time, while the new ZIP writer came within 0.22 s and retained the existing ZIP workflow. DiskMiser produces standard ZIP and uses ZIP64 when needed.

## Implementation and tests

The writer uses [Rayon](https://docs.rs/rayon/) to prepare ordered groups of small files and [flate2](https://docs.rs/flate2/) with the [zlib-rs](https://docs.rs/zlib-rs/) backend. Each batch has at most 256 items and 16 MiB of source data. The final ZIP writer copies the prepared payloads in order and assigns headers at their output offsets. Files over 2 MiB stream directly. Verification workers share the ZIP directory index and use independent buffered readers. ZIP directory metadata still grows with the entry count.

Run `cargo test --release --locked --lib archive::` from the source tree to check round trips, mixed compression modes, ZIP64 offsets and entry counts, change detection, cancellation, destination conflicts and the verification requirement before recycling.

Run `cargo test --release --locked --lib archive::benchmark::measure_verification -- --ignored --nocapture` to time the four workloads above. The optional `archive::benchmark::verify_large_archive` test uses the same command with that test name and requires 25 GiB of free space. Both tests create temporary files under `target` and leave the system trash alone.
