# Lumen Search

Lumen is a native Windows launcher written in Rust. Press **Alt+Space** to search installed apps, files and folders or calculate an expression. The launcher runs in the system tray and keeps a local index of names and paths.

## Build and run

Use 64-bit Windows 11, a recent stable Rust toolchain with the `x86_64-pc-windows-msvc` target, and Visual Studio Build Tools with the C++ desktop workload and Windows SDK. The project uses Rust 2024 and has been tested with Rust 1.100.1. The SDK resource compiler embeds the generated application icon when available.

```powershell
git clone https://github.com/srijannq/lumen-search.git
Set-Location lumen-search
cargo build --release --locked
.\target\release\lumen.exe
```

The first launch populates the application list and starts indexing drives in the background. File results become available once the first catalog is published. Subsequent launches can search the saved catalog during a refresh. Open **Settings** to see indexing progress, the number of skipped entries, or to rebuild the index.

Run `lumen.exe --hidden` to start in the tray. Opening a second instance brings up the existing search window. Use **Quit Lumen** in Settings or the tray menu before replacing the executable.

## Everyday use

| Action | Control |
| --- | --- |
| Show or hide search | Alt+Space by default |
| Move through results | ↑ and ↓, Page Up and Page Down, or the mouse wheel |
| Change category | Tab or Shift+Tab cycles All, Apps, Files and Folders |
| Open a result | Enter or click |
| Show a filesystem item in Explorer | Ctrl+Enter or Ctrl+click |
| Copy a calculation | Copy, Enter, or Ctrl+C with no text selected |
| Open settings | Ctrl+, or the gear button |
| Dismiss the window or leave settings | Escape |

Search for `code` to prioritize matching applications over documents. Try `vsc` for an app whose name contains those letters in order, or `Documents/report` to restrict filename matches to a parent path containing `Documents`. The **Files** filter is useful when a query looks like arithmetic.

In **All**, typing `29 / 5`, `29 ÷ 5` or `29 divided by 5` displays **5.8**. The calculator supports decimal numbers, parentheses, signed values, addition, subtraction, multiplication, division, integer powers and postfix percentages. For example, `200 * 15%` gives `30`. A plain number still searches filenames. The parser uses checked integer fractions for intermediate values and rounds non-integer answers for display and copying.

Settings include System, Light and Dark themes, three glass levels, optional launch at sign-in and a choice of global shortcuts. If another app owns Alt+Space, click the shortcut setting to cycle through available alternatives. The tray icon remains available.

## Architecture

A single process owns the native window and coordinates several worker threads. The UI never walks a drive while handling a keystroke.

```mermaid
flowchart LR
    UI["Win32 window"] -->|expression| Calc["Arithmetic parser"]
    Calc -->|answer| UI
    UI -->|query and generation| Worker["Search worker"]
    Shell["Windows AppsFolder"] --> Worker
    Scan["Fixed-drive scan"] --> Cache["Local binary catalog"]
    Cache -->|read-only mapping| Worker
    Watch["Directory notifications"] -->|changes| Worker
    Worker -->|ranked results| UI
    UI -->|user opens a result| Launch["Windows Shell"]
```

### From a keystroke to a result

1. **Input and calculation.** The window checks the All category for a supported arithmetic expression. Calculations run locally. A new query advances a generation counter, including when the calculator takes over.
2. **Matching.** The search worker combines apps from the Windows Shell, the saved catalog, recent launches and changes since the last scan. It checks the generation between chunks to abandon superseded queries. The window discards late replies.
3. **Ranking.** Application priority applies before the catalog candidate limit and again at the final sort. Exact matches, prefixes, word boundaries, location and recent launches influence the order within a group. Installed apps also support ordered-letter matching. The engine retains up to 160 catalog candidates, merges the other sources, removes duplicates and returns up to 100 results.
4. **Presentation.** Direct2D draws the visible rows. DirectWrite handles text layout. Installed app icons arrive on a separate thread. Opening a result delegates to Windows Shell. Explorer selection uses the native item-selection API.

### Design choices and tradeoffs

| Choice | Why it fits Lumen | Cost |
| --- | --- | --- |
| Rust, Win32, Direct2D and DirectWrite | A single native executable can handle input, rendering and search without bundling a browser engine. Windows supplies the Acrylic backdrop. | The UI is Windows-specific. Custom controls require manual keyboard, DPI and accessibility work. |
| Dedicated filename catalog | Coverage follows readable fixed drives without depending on Windows Search indexing preferences. File contents stay out of the catalog. | The initial scan costs disk I/O. Protected locations and some reparse points are skipped. Full-text search is outside the current scope. |
| Chunked, memory-mapped storage | Each chunk shares parent strings and separates lowercased search keys from original names. The OS can page catalog data in as needed. | Mapped pages contribute to working set. Long searches can touch much of the catalog. A rebuild needs space for a second copy. |
| Incremental changes plus periodic reconciliation | Directory notifications update an in-memory overlay without rewriting the catalog for each change. A completed scan replaces the old file in one rename. | Missed events, moves of whole folders and changes while Lumen was closed can leave temporary stale results. Rebuild the index to reconcile immediately. |
| Bounded arithmetic parser | No expression is passed to a shell or scripting engine. Incomplete expressions and division by zero have explicit UI states. | Very large values, deep nesting and fractional exponents are limited. |

### Source map

| File | Responsibility |
| --- | --- |
| [main.rs](src/main.rs) | Startup, command-line flags and local diagnostics |
| [window.rs](src/window.rs) | Message loop, window placement, hotkeys, tray and clipboard |
| [view.rs](src/view.rs) and [paint.rs](src/paint.rs) | Layout, hit testing, themes, text and app icons |
| [worker.rs](src/worker.rs) | Background jobs, cancellation and index refresh |
| [catalog.rs](src/catalog.rs) | Drive enumeration, binary format, validation and mapping |
| [search.rs](src/search.rs) | Matching, ranking, filters and deduplication |
| [platform.rs](src/platform.rs) | Shell integration, change tracking, settings storage and sign-in preference |
| [calculator.rs](src/calculator.rs) | Expression parsing, checked arithmetic and answer formatting |
| [build.rs](build.rs) | Native icon generation and resource compilation |

## Local data and security

Lumen uses the current Windows account. Run it as a standard user. The app has no search backend on the network and includes no telemetry. Windows Shell, cloud-backed drives and programs you open can still access the network.

- `%LOCALAPPDATA%\LumenSearch\catalog.bin` contains names and parent paths in a readable binary format. It is **not encrypted**. Treat the catalog and temporary `.part` files as private. The scanner only needs directory metadata.
- `settings.txt` stores the theme, glass level and shortcut selection. Launch at sign-in is opt-in and uses the current user's `LumenSearch` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
- Recent launches stay in process memory. The optional `--benchmark` flag writes `benchmark.txt` with sample query timings and counts, then exits. It can build a missing index. It measures search work only.
- The catalog loader checks structural bounds and row types. It keeps a read-only file handle that denies concurrent writes. A newly built catalog replaces the old file by rename. These checks do not authenticate local data against someone who can write to your account.
- Results can include executables, shortcuts and files with registered handlers. Check the displayed location before opening an unfamiliar result. Use Ctrl+Enter to inspect it in Explorer. Search ranking does not establish trust.

To clear local data, disable launch at sign-in if enabled, quit Lumen, then remove only the LumenSearch folder under LocalAppData. Launching again recreates the index.

## Verification

```powershell
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

The tests cover app-first ranking, category filters, Unicode names, index replacement and malformed catalogs, filesystem path checks, arithmetic, offscreen rendering and copy actions using a test clipboard. They do not exercise every Windows Shell handler or live desktop configuration. Keep `Cargo.lock` under version control and review pinned versions against the [RustSec advisory database](https://rustsec.org/advisories/) when updating dependencies.
