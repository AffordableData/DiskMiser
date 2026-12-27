# DiskMiser CLI

Run `diskmiser-cli` in any folder for the 20 largest immediate children. On Windows, run `.\diskmiser-cli.exe` from the extracted package. The CLI reads local metadata. It never deletes files, invokes Git, opens a window or contacts AI providers.

## Follow the largest branches

From the extracted Windows package, show the three largest **subfolders in each folder**, down to three levels on the D drive.

```powershell
.\diskmiser-cli.exe D:\ --tree --dirs -n 3 -d 3
```

For example, the tree column might look like this. Read down a branch to see where the space goes. A trailing slash marks a folder. `[+4 more]` means four more matching children were left out by the per-folder limit.

```text
├── projects/  [+4 more]
│   ├── site/
│   │   └── node_modules/
│   ├── app/
│   │   └── target/
│   └── assets/
└── photos/
    └── raw/
```

- `--tree` or `-T` defaults to three levels and five entries per folder. Omit `--dirs` to include files. A large file can take a place in the top results and has no children.
- With no other view selected, `-d 2` or deeper automatically prints a tree in text mode. Use `--flat` for a single ranking across those levels. Explicit recursive views like `--dirs` stay ranked unless you add `--tree`.
- `-n` limits each folder in a tree and each root in a flat list. `-n 0` shows all matches. `-d 0` shows just the root total. Limiting the view never drops deeper files from folder sizes.
- JSON stays flat and uses absolute paths. Omit `--tree` for scripts.

## Examples

| Command | What it shows |
| --- | --- |
| `diskmiser-cli` | Rank the 20 largest files and folders directly inside the current folder. |
| `diskmiser-cli . -n 3 -d 2` | Show three entries at the top level and up to three children inside each displayed folder. |
| `diskmiser-cli . -T --dirs -n 1 -d 5` | Follow the largest subfolder at each step, up to five levels deep. |
| `diskmiser-cli . --flat -n 10 -d 3` | Rank the ten largest items across the first three levels in one list. |
| `diskmiser-cli . --files --min-size 500MiB -n 10` | Find the ten largest files of at least 500 MiB anywhere below this folder. |
| `diskmiser-cli . --dirs --sort count` | Rank folders by how many files they contain, including descendants. |
| `diskmiser-cli . --extensions` | Group files by extension and rank the groups by total size. |
| `diskmiser-cli . -f --sort modified --min-size 1GiB` | Find files of at least 1 GiB with the most recent changes. |
| `diskmiser-cli . --cleanup` | List cleanup candidates by size with a reason for reviewing each one. |
| `diskmiser-cli .claude/worktrees --worktrees --sort modified --reverse` | Sort possible linked Git checkouts by folder timestamp, oldest first. |
| `diskmiser-cli --summary Downloads Documents` | Compare totals for two folders without listing their contents. |
| `diskmiser-cli.exe D:\ --files -n 25 --json` | Return the 25 largest files on D as JSON for a script or agent. |
| `diskmiser-cli /var -x -d 2 --exclude '*.tmp' --exclude cache` | Show two levels under /var on one filesystem, skipping temporary files and items named cache. |

## Reading the numbers

The totals use **logical lengths**, like apparent size in Unix disk tools. Each path counts separately, including hard links. Sparse files, shared blocks and compression can change how much storage a deletion actually recovers. DiskMiser includes hidden files. It skips symbolic links, Windows reparse points and special files. Percentages and bars compare each row with the entire scanned root after exclusions. Rows at different depths may overlap, so use the summary for the total.

- **Result depth.** Immediate children have depth 1. `-d 2` includes grandchildren. `-d 0` or `-s` shows only totals. Limiting the displayed depth preserves the full totals of deeper folders.
- **Views.** Choose one of `--all`, `--files`, `--dirs`, `--extensions`, `--cleanup` or `--worktrees` for recursive results. Add `-d` to limit the depth. Extension grouping combines final suffixes without regard to case. An extension row uses the newest matching file's timestamp.
- **Candidates.** A `.git` file marks a possible linked worktree. Neither its age nor its size establishes that it is safe to remove. Review registration, commits and changes in the desktop app. The cleanup list can contain both a checkout and a cache inside it.
- **Ranking.** `--sort size` is the default. `--sort count` ranks by contained files and `--sort modified` by the item's own timestamp. Add `-r` to reverse. Use `-n 0` to return every match. `--min-size` filters rows after aggregation. Units use powers of 1024, so `1.5G`, `1.5GB` and `1.5GiB` all mean 1,610,612,736 bytes.
- **Scan limits.** Repeat `--exclude` for globs matching a basename or a path relative to the root. Quote patterns to keep the shell from expanding them. An excluded folder is pruned before traversal. `-x` avoids crossing device boundaries on Unix. `-t 4` limits the scan to four threads.
- **Display.** `--bytes` prints exact counts. `--no-bars` hides the chart. Interactive stderr shows estimated progress and the number of folders read out of those discovered so far. `--no-progress` disables it. `--help` lists all switches.

## Automation

`--json` emits one UTF-8 document on stdout with no progress. This PowerShell example keeps a usable partial scan and reports the largest files.

```powershell
$report = .\diskmiser-cli.exe . --files --top 10 --json | ConvertFrom-Json
if ($LASTEXITCODE -notin 0, 3) { throw "DiskMiser failed with code $LASTEXITCODE" }
if ($report.reports[0].summary.partial) { Write-Warning "Some entries were unreadable" }
$report.reports[0].entries | Select-Object bytes, path
```

On Linux or macOS, use `jq` to extract size, file count and path for the five largest directories.

```sh
diskmiser-cli . --dirs -n 5 --json | jq '.reports[].entries[] | {bytes, files, path}'
```

The document contains `schema_version` (currently 1), `reports` and `errors`. Reports follow the successful input roots in order. A failed root contributes an error with `path` and `message`. Other roots still run.

| Field | Meaning |
| --- | --- |
| `reports[].root` | Absolute scanned root |
| `summary.bytes`, `files`, `folders` | Totals before result limits, excluding the root directory itself |
| `summary.matches` | Number of rows before the top limit |
| `summary.partial`, `skipped`, `errors` | Any unreadable items, count, and a bounded sample of messages |
| `summary.links`, `excluded` | Links and special files, and separately the entries pruned by scan options |
| `summary.elapsed_ms`, `available_bytes`, `volume_bytes` | Scan duration and volume information, with null for unavailable volume data |
| `entries[].kind`, `path`, `extension` | File or directory with absolute path, or extension group with a lowercase suffix and null path. Empty suffix means no extension |
| `entries[].bytes`, `percent`, `files`, `folders` | Logical bytes, share of the scanned total from 0 to 100, and counts |
| `entries[].modified_unix`, `partial`, `hint`, `reason` | Epoch seconds or null, incomplete data flag, and optional cleanup evidence |

Paths containing invalid Unicode use replacement characters. Never use the reports to automate deletions without reviewing the original paths.

| Exit | Meaning |
| --- | --- |
| 0 | All roots scanned. Skipped links and requested exclusions are expected. |
| 1 | A root failed or there was an output error. Check the errors even when reports were returned. |
| 2 | Invalid arguments. Usage diagnostics go to stderr. |
| 3 | Reports are available but one or more items were unreadable. |

## Headless build

From the repository root, build the CLI without desktop libraries. The second command runs its tests.

```sh
cargo build --release --locked --no-default-features --bin diskmiser-cli
cargo test --release --locked --no-default-features --bin diskmiser-cli --test cli
```
