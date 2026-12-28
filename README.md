# DiskMiser

Find out what's filling a drive, zoom into the largest folders and decide what to keep. DiskMiser pairs an interactive treemap with a read-only command-line tool. Both use the same Rust scanner.

![DiskMiser demo showing how to explore Downloads, inspect an installer, select two files totaling 39.8 GiB, review the trash confirmation and go back](https://raw.githubusercontent.com/AffordableData/DiskMiser/main/docs/diskmiser.gif)

## Get DiskMiser

**[Download the Windows x64 ZIP](https://github.com/AffordableData/DiskMiser/releases/latest)** from GitHub Releases. Extract the ZIP, then open `DiskMiser.exe`. The same folder contains `diskmiser-cli.exe`, the [CLI guide](CLI.md) and the [compression guide](COMPRESSION.md). The Windows executables are unsigned.

From the extracted folder, start the desktop app at a specific path or list the three largest subfolders at each of three levels.

```powershell
.\DiskMiser.exe "D:\projects\example\.claude\worktrees"
.\diskmiser-cli.exe D:\ --tree --dirs -n 3 -d 3
```

For Linux and macOS, see the [source build instructions](#build-and-test). File operations require confirmation in the desktop app. Scanning and viewing disk usage work locally without an AI account.

## Start with a drive

**Storage overview** lists drives, free percentages, available bytes and total capacity. Each bar shows used space. Amber means under 20% free and red means under 10% free. Click a drive, choose a folder or type a path. Use the drive icon beside the DiskMiser logo to return to the overview. Drive information refreshes periodically while the overview is open.

The progress bar estimates the share of directory branches scanned. It uses the same pass that builds the map. A few large branches can take longer than the estimate suggests. File counts, throughput and the folder queue show actual progress. You can cancel the scan and return to the previous result.

## Find space

- Larger rectangles represent more bytes. Folders keep their colors as live updates resize and rearrange the map. A brown corner means there is a reason to review the item.
- Hover or click to see the path and share of the current view. Double-click a folder to zoom in, middle-click to go back, or right-click for actions. Use the breadcrumbs to jump to a parent folder.
- The map combines tiny entries. Switch to the list for individual items, including zero-byte files. The Contents search matches file and folder names throughout the scan.
- **Cleanup** ranks possible build output, caches, old downloads, large old files, temporary files and Git checkouts by size. Use the filter to narrow the list. A name like `dist` can also hold the only copy of a release. Check before removing it.
- Download and temporary file suggestions use modification age of at least 30 and 7 days respectively. Other old-file suggestions require at least 10 MiB and 365 days. Directory dates can change independently of files inside them. Parent and child suggestions can overlap.

The status bar shows volume free space separately from scanned logical bytes. Hard links can count more than once. Sparse files, compression, shared blocks, open files and items in the trash can affect space recovered. Links, reparse points (including some cloud placeholders) and special files are skipped. Click the skipped count for a breakdown and examples of access errors. The live preview shows the largest top-level entries found so far. The completed map supports selection and zoom.

## Select multiple items

Use **Ctrl+click** (Command+click on macOS) to add or remove files and folders in the map, sidebar, search results or table. The selection panel shows the combined size. Clicking normally selects just one item. Right-click a selected item to act on the group. **Esc** clears the group.

If you pick both a folder and one of its children, the most recent pick replaces the overlapping one. This avoids counting the same data twice. Live changes preserve selections by path. Git worktree review checkboxes stay separate.

Use **Copy paths**, **Hide**, **Refresh**, **Move**, **Compress separately**, **Move to trash** or **Delete permanently** on the group. Review all listed paths in one confirmation before making file changes. Compression creates one ZIP beside each selected item. Each confirmed item runs as an independent operation, so a failure on one item can leave other changes completed.

## Live changes

**Live** watches the scan root for filesystem events. DiskMiser groups nearby events, rechecks affected folders and indexes newly discovered branches. A brief gold highlight marks changes on the map and in lists. A removed item highlights its nearest remaining parent. A burst of changes can trigger a full rescan in the background.

Updates wait while you have a menu or confirmation open. Pause by clearing **Live**. Turning it back on rescans for missed changes. Some network drives and OS watch limits prevent reliable monitoring. If live updates fail, check the status in the sidebar, retry or use **F5**. Right-click **Refresh** to update just the selection.

## Background operations

After confirming a ZIP, move, deletion, Recycle Bin emptying or Git worktree removal, keep browsing or start another scan. Each request appears in the same **Operations** window with its own status and result. Drag the window by its title bar, use **Hide** or **×** to put it away, and click **Operations** on the toolbar to bring it back. The toolbar shows the active count. The window keeps up to 32 finished results for this session.

- Up to three independent operations run at once, including up to two ZIPs. The rest wait for a slot. You can cancel a waiting request or cancel a running ZIP before recycling begins. Other file changes cannot be canceled once running.
- Each ZIP reports creation and verification progress separately. Canceling during the final source check can leave a verified ZIP alongside the original. Check the result for details.
- Permanent deletion shows one progress bar covering three passes. DiskMiser verifies the snapshot, checks current contents and then removes the confirmed entries. The count shows files and folders in the current pass, including the selected item. The percentage measures completed work across passes. Each pass can take a different amount of time.
- Moving to trash shows verification progress. The system handles the final move and emptying the Recycle Bin without providing item counts to DiskMiser.
- For large deletions, up to four workers shared across jobs process independent files. Folders are removed after their children. An error stops new work, although a file operation already underway can finish. DiskMiser combines notifications inside the deleting folder into a single refresh after the job finishes, including after a partial failure.
- DiskMiser reserves sources and destinations as soon as you confirm. If another operation needs an overlapping path, it reports the conflict. Review and request it again when the first operation finishes. These checks apply within this instance of DiskMiser.
- Finished jobs refresh the affected locations in the current scan even when **Live** is paused. Closing the app waits for operations to finish. Choose **Keep open** to cancel that exit.

## File actions

**Open** launches the default application. Only open files you trust. **Reveal** uses the file manager. **Properties** opens the Windows properties sheet or a details panel. The copy icon copies the path. **Move** requires a destination on the same filesystem and refuses to overwrite.

- **Hide** removes an item from the current view and adjusts visible sizes. Use **Show hidden** to restore hidden entries. Actions on a folder still include everything hidden inside it. The inspector and scan totals include those entries.
- **Compress to ZIP** saves an archive such as `Reports.zip` beside the selection. **Fast ZIP** compresses small files in parallel and stores recognized compressed formats as-is. **Compress all files** attempts DEFLATE even for existing archives and media. Both modes preserve the top-level folder and compare every entry with the original before publishing. See [compression modes and measurements](COMPRESSION.md).
- **Move to trash** uses the system trash or Windows Recycle Bin after confirmation. If recycling fails, DiskMiser reports the error. Space may remain occupied until the recycled items are permanently removed.
- **Delete permanently** uses a separate confirmation and bypasses the trash. A failure partway through deletion can leave only part of a folder. Git worktrees use a separate review and removal process.

The scan root, Git metadata, folders containing it, unreadable subtrees and some system locations are protected from ordinary removal and moves. DiskMiser rechecks names, types, file sizes, modification times and Git markers before acting. Stop active writers first because files can still change during an operation.

Keep enough space for a complete ZIP. A pre-existing archive, links or unreadable files prevent publication. Original files stay in place by default. The optional checkbox moves them to the system trash only after verification and another source check. ZIP omits some metadata, including alternate streams, permissions and extended attributes.

A folder containing an ordinary Git repository can use this option. Its hidden `.git` directory goes into the verified archive. Check for other checkouts that depend on this repository before enabling it. When DiskMiser finds a `.git` file, registered worktrees, submodule data or certain incomplete Git layouts, the dialog explains why the originals will stay in place. For a multi-selection, deselect the protected items to enable recycling for the rest.

| Shortcut | Action |
| --- | --- |
| Ctrl or Command + F | Focus search |
| Ctrl or Command + click | Toggle an item in the selection |
| Enter | Scan the typed path or zoom into a selected folder |
| Backspace | Go up one folder |
| Alt + Left or Right | Back or forward |
| Middle mouse button | Back to the previous view |
| Mouse Back or Forward button | Back or forward |
| F5 | Rescan the full root |
| Shift + F5 | Refresh the selection |
| H | Hide selected files and folders |
| Alt + Enter | Open Properties |
| Delete | Confirm moving to trash or open Git review |
| Shift + Delete | Review permanent deletion |
| Escape | Close a dialog, clear a group or reset the filter |

## Delete selected Recycle Bin items on Windows

1. Right-click `$Recycle.Bin` or an item inside it on the map or in the list. Choose **Review Recycle Bin**. **Delete** and **Shift+Delete** also open this review inside the bin.
2. Check individual rows. Search by original name or location, or sort by size, deletion date or name. Folder sizes come from the scan when available. Ctrl+clicking whole recycled entries on the map preselects them if all entries match. Opening the bin itself starts with nothing checked.
3. Choose **Review deletion**. Check every original path, including any selections hidden by the search. Confirm and click **Delete permanently**. The result appears in **Operations**.

The list shows whole entries for your Windows account on one drive. A recycled folder includes everything inside it. To keep part of a folder, restore it in Windows first. Selecting a nested file or a metadata record never selects its entire folder for you.

DiskMiser rechecks the selected Windows entries immediately before deletion. If an entry was restored, removed or replaced, the request stops. Refresh the list and select again. A Windows error during deletion may leave some items already removed.

**Empty Recycle Bin** is a separate action on the drive's bin. It permanently removes all of your recycled entries on that drive.

## Review AI worktrees

1. Scan the **parent** of your checkouts, such as `.claude/worktrees` or `.codex/worktrees`. Open **Worktrees**. A regular `.git` file identifies a candidate. Submodules and broken registrations can appear here too.
2. Use **Check with Git** on one checkout or check all the filtered rows. Git must be on PATH. Review the branch, changes, ignored data and merge evidence. **Oldest folders first** uses directory modification time. **Eligible only** becomes available after checking.
3. Verify that no editor, agent or build still needs the checkout. DiskMiser cannot establish this from Git. Mark eligible rows for a batch or open one review. Inspect the paths and the ignored folders, then explicitly confirm.

**Worktree removal is permanent and bypasses the trash.** DiskMiser runs `git worktree remove` without force after a fresh check. Branch refs remain. If one removal fails, the batch stops and reports how many succeeded. Earlier removals stay in effect.

The review checks local registration, the administrative backlink, change and lock state, nested registered checkouts, and whether HEAD is an ancestor of the **current branch of the primary checkout**. This may differ from the remote default branch. It does not fetch anything. Squash merges, unmerged work, ambiguous configuration, submodules, unusual layouts and other uncertain states can require manual review. Use Git checks only on repositories you trust.

Ignored entries normally block removal. Recognized ignored directories include `node_modules`, `.next`, `.turbo`, `__pycache__`, `.pytest_cache`, `.ruff_cache`, `.mypy_cache` and `target` alongside a Cargo manifest. Git will erase **everything inside** the listed directories. DiskMiser does not individually validate their contents.

## Ask AI in a terminal

Select any file or folder, choose **Ask AI** and pick [Codex](https://developers.openai.com/codex/cli/reference/), [Claude Code](https://code.claude.com/docs/en/cli-reference) or [GitHub Copilot](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference). Install and sign in to the CLI first. DiskMiser looks for an executable on PATH and checks common install locations including WinGet. Windows requires a native `.exe`. DiskMiser has no API-key form.

Review the working folder and editable selection context. The context starts with the path, item type, logical size and available Git review summary. Enter a question or task and choose **Open terminal**. The CLI starts interactively in the selected directory or the parent of a selected file. Continue the conversation and respond to permission prompts there. The session runs independently of DiskMiser.

Only use this in folders you trust. CLI tools can read or modify files, contact their providers and run commands according to their own permissions and account settings. DiskMiser supplies no automatic approval flags. The prompt is a command-line argument and may be visible to other local processes. Keep secrets out of it.

## Command line

Run `diskmiser-cli` from a terminal or an agent. With no options it ranks the 20 largest items directly inside the current folder. Use `--tree` to follow the largest branches. With no explicit view, `-d 2` or deeper also prints a tree. In a tree, `-n` applies separately inside each folder. Add `--flat` to rank the entire depth together. The [CLI guide](CLI.md) covers filtering, JSON fields and exit codes.

Run these PowerShell examples from the extracted release folder. If you built from source, the release binaries are in `target\release`.

```powershell
# Rank the 15 largest files and folders at the root of the D drive.
.\diskmiser-cli.exe D:\ -n 15

# Follow the three largest subfolders in each folder, three levels deep.
.\diskmiser-cli.exe D:\ --tree --dirs -n 3 -d 3

# Show two levels of files and folders, up to five entries per folder.
.\diskmiser-cli.exe . -d 2 -n 5

# Return up to 20 files of at least 100 MiB anywhere below here as JSON.
.\diskmiser-cli.exe . --files --min-size 100MiB --json

# Rank possible linked Git worktrees by size for manual review.
.\diskmiser-cli.exe "D:\projects\example\.claude\worktrees" --worktrees
```

The command-line report uses familiar conventions from [GNU du](https://www.gnu.org/software/coreutils/manual/html_node/du-invocation.html), [dust](https://github.com/bootandy/dust) and [ncdu](https://dev.yorhel.nl/ncdu/man). File operations remain in the desktop app.

## Build and test

Install stable Rust and the native build tools for your platform. On Windows use MSVC with the Windows SDK. On Linux use a desktop with OpenGL, X11 or Wayland and a file-dialog portal. On macOS use Xcode command-line tools. Run from this directory.

```text
cargo build --release --locked --bins
cargo build --release --locked --no-default-features --bin diskmiser-cli
cargo run --release --locked -- "path/to/folder"
cargo run --release --locked --example measure -- "path/to/folder"
cargo test --release --locked
cargo fmt --all -- --check
cargo clippy --release --locked --all-targets -- -D warnings
```

The measure example reads metadata and prints counts and elapsed time. Normal tests use temporary directories and Git repositories. The optional Windows test `cargo test --release --lib recycle_round_trip -- --ignored` recycles a new temporary file and restores that exact path. The optional `cargo test --release --test recycle_bin -- --ignored` test recycles disposable fixtures, permanently removes the selected entry and verifies that the other can still be restored.

To compare permanent deletion with progress counting off and on, run `cargo run --release --locked --example measure_delete -- 6`. Each block creates and removes four disposable trees in the system temporary directory. It times validation through deletion, excluding fixture creation and the initial scan. Run `cargo test --release --locked --lib --bin diskmiser measure_ -- --ignored --nocapture` to measure counter publication and headless UI drawing separately.

The scanner uses bounded batches on a Rayon thread pool, a flat node array, per-folder child indices and bottom-up size totals. The egui frontend virtualizes the list and limits treemap detail by visible area. The storage and Git modules have no dependency on the UI. This release has been exercised on Windows. The included CI matrix is intended to verify Windows, macOS and Linux builds when run.

## Package a Windows release

On Windows x64 with the MSVC Rust toolchain, Python 3.11 or later and WinGet, run `py -3 tools/package_windows.py` from the repository root. The script builds both executables, gathers dependency and font notices, verifies the ZIP contents and validates the WinGet manifests. The ZIP, SHA-256 checksum and manifests go under `dist/public/<version>`. Publication is a separate step.

## Contributing

Use [GitHub Issues](https://github.com/AffordableData/DiskMiser/issues) for bugs and feature requests. Include the operating system, DiskMiser version and steps to reproduce. Remove private paths, filenames and prompts from screenshots and logs. For file operations, reproduce with disposable data and include a regression test with your pull request.

## License

DiskMiser is available under the [MIT License](LICENSE). Dependencies and bundled fonts retain their respective licenses. The Windows release includes `THIRD-PARTY-NOTICES.txt`.
