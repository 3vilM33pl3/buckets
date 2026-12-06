# Buckets desktop

A desktop app for buckets, made for artists as much as for programmers. It
shows who needs what from whom as a map, compares textures visually, and makes
file locks visible and easy to take.

![Expectation map](docs/map.png)

## What it does

**Expectation map.** Buckets are cards and expectations are arrows from the
bucket that delivers to the bucket that needs it, coloured by state: Pending
(asked), In progress, Delivered (waiting for the receiver to accept), Met and
Blocked. Click an arrow's label to move it along; double-click a bucket to open
it.

**Buckets in buckets.** A bucket can hold buckets, and one bucket can sit in
several holders at once (`buckets holder add`). That makes a semilattice, not a
tree (Alexander, "A City is Not a Tree"), so the map does not fall back on a
folder tree: holders are drawn as overlapping regions. Holders of one kind
(say, disciplines) become columns, of another kind (places) rows, and a bucket
sits where its holders cross: brick is where texturing, Island Market and Lock
12 overlap. Holders inside holders (Act 1 holds Island Market and Lock 12) get
an outer region. The sidebar lists the holders with an eye to hide a region,
and gives every bucket one coloured dot per holder. Until any bucket holds
another, the map is a plain flow from left to right.

**Semantic zoom.** The detail slider (bottom right), Ctrl +/−, Ctrl+scroll and
pinch step through four levels. Each level answers a different question and
looks different, going from the whole pipeline down to one bucket's files:

| Level | Question | Picture |
| --- | --- | --- |
| Flow | Where is work stuck? | Buckets in delivery order, each with a queue of open work (asked, in progress, blocked, delivered and waiting to be checked). Line thickness is the open work between two buckets, the longest open chain glows, and a ranked list shows what holds the most buckets up, with who asked. |
| Groups | How is the work organised? | The overlapping regions described above, with Group by. |
| Connections | Who do I depend on, who depends on me, who do I talk to? | One bucket in the middle, what it waits on to the left, who depends on it to the right, and their dependants fading out further along. The people involved, and why. |
| Files | What went where? | One bucket's files in the middle with thumbnails and locks, lines to the buckets each file was delivered to (at which commit, flagged when the file changed since), and the files that came in from upstream. |

Click a bucket in Connections or Files to centre on it.

**Group by.** A lens per holder kind (Discipline, Place, ...) shows each bucket
once, under one holder, which makes the semilattice a tree for a moment. The
other holders stay visible as "also in" tags, and nested holders show as
sub-groups. All overlaps goes back to the regions. Zoom hides detail; a lens
hides overlap.

**Bucket page.** Overview shows what is expected from the bucket as cards with
the Asked → Working → Delivered → Accepted steps, thumbnails of the delivered
files, the commit the delivery is pinned to, Compare with last delivery (the
image diff between the pinned version and the working copy), Withdraw and
Deliver. Below, what the bucket is waiting on, with Accept and Send back.
On the right: a small drawing of the buckets it sits in (and what else is in
them), and the locks on its files. Changes, Files and History are as before.

**Waiting on me** lists deliveries to accept and requests to deliver for the
buckets you work in (pick them from your name in the top bar). **List** shows
every expectation in a table, and **Board** is the stage board from before.
Ctrl+K jumps to a bucket, file or expectation.

![Bucket page](docs/bucket.png)

**Board.** The stage view from earlier versions:

**Pipeline board.** Every bucket is a stage, ordered so that a stage comes
after the stages it expects work from. Each stage shows:

- what it has to deliver to others (pebbles), with a tick box per request and
  **Finalize** for the selected ones (or all of them);
- what it is waiting on (expectations), with their state;
- uncommitted files, locks and the last commit.

**New expectation** opens a dialog with "Delivered by → Needed by" and a
description, the same as `buckets expect "…" --from A --in-bucket B`.

**Changes.** The files that differ from the last commit, grouped as Modified,
New and Deleted, with a commit box underneath (Ctrl+Enter commits). If a
changed file is locked by someone else the app says so before you try.

**Visual diffs.** Select a texture to compare the committed version with the
working copy:

- side by side, swipe (drag the handle), onion skin (opacity slider) and a
  difference heat map, with the share of changed pixels and mean/max change;
- R, G, B and A channel isolation (alpha shows as greyscale);
- checker, black, grey or white background;
- wheel to zoom around the cursor, drag to pan, double-click or F to fit,
  0 for 1:1. Views stay in sync in side-by-side mode.

PNG, JPEG, TGA, TIFF, BMP, WebP, GIF, EXR and HDR are decoded (HDR is clamped
to 0–1 for display, 16-bit shown at 8-bit). `.blend` files show the thumbnail
Blender saves inside them, including compressed files. Text files (configs,
scripts, `.usda`, Markdown) get a line diff. Other files show size and hash
before and after, plus **Open in Blender / Houdini / Unreal Editor** (the
default app for the file) and **Show in folder**.

![Texture diff](docs/texture-diff.png)

**History.** Commits newest first with +added ~modified −deleted counts, the
files each commit changed, and the same viewer between a commit and the one
before it. **Restore this version** puts an old version back in the working
folder (`buckets revert <file> --commit <id>`).

**Files and locks.** The Files tab lists every file by folder, with filters for
scenes (Blender, Houdini, Unreal, Substance), images, locked and mine. Lock or
unlock one file from its row, or tick several and lock them together. The
**Locks** page lists every lock in the repository with who holds it and since
when; breaking someone else's lock asks first.

**Activity.** Every commit across the pipeline by day; click one to open it.

**Sync.** Push copies committed objects to the remote store (a NAS folder, set
in Settings). Pull in a bucket fetches and updates its working files; "Pull,
overwriting local edits" and stash/restore are in the bucket's ⋯ menu.

The app refreshes when its window gets focus (after you save in another app)
and every 20 seconds while visible. Dark and light themes; dark is the default.

### Keyboard

| Key | Action |
| --- | --- |
| Ctrl+Enter | Commit (in the message box), confirm a dialog |
| Ctrl+R | Refresh |
| Ctrl+K | Jump to a bucket, file or expectation |
| Ctrl + / Ctrl − | More or less detail on the map (also Ctrl+scroll, pinch) |
| Esc | Clear the selection on the map |
| `/` | Filter the file list |
| ↑ ↓ or J K | Next / previous file |
| 1 2 3 4 | Side by side, swipe, onion skin, difference |
| C R G B A | Colour or a single channel |
| F, 0 | Fit, actual size |

## How it is built

- `src-tauri/`: a [Tauri 2](https://tauri.app) app in Rust.
  - Reads go through the **buckets library** (`buckets` crate): the same
    database connection, manifests, stat-cached scanner, object store and lock
    table that the CLI uses.
  - Changes (commit, lock, unlock, finalize, expect, expectation steps,
    holder add/remove/kind, create, revert, stash, push, pull, remote set) run
    the **buckets CLI** with `--json`. Those commands live in
    the CLI binary and carry the safety rules (lock checks, transactions,
    atomic writes), so the app can never disagree with the CLI.
- `ui/`: plain HTML, CSS and JavaScript modules, no build step. The map's
  layout (regions, lanes, arrow routing, semantic zoom) is in `ui/js/map.js`.

One window works on one repository, because the library keeps one global
database connection. Opening another repository restarts the app on it.

## Run it

Linux needs WebKitGTK:

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev
```

macOS needs nothing extra. Windows needs WebView2 (already on Windows 11).

The `buckets` CLI must be installed (on PATH, in `~/.cargo/bin`, next to the
app, or set in Settings), and the database reachable the usual way
(`DATABASE_URL`, the repository's `db_config.toml`, or `buckets setup`).

```bash
cd buckets-desktop/src-tauri
cargo run -- /path/to/repo        # or set BUCKETS_REPO, or pick it in the app
```

Packages (`.deb` and AppImage on Linux, `.dmg` on macOS, installer on
Windows):

```bash
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

The app lives outside the root Cargo workspace on purpose, so building the CLI
does not need WebKitGTK.

### Settings

Stored in `~/.config/buckets-desktop/settings.json` (platform config folder
elsewhere): recent repositories, CLI path, theme, and whether to run the
semantic duplicate check when adding expectations (off by default, because the
first run downloads a 90 MB model). Locks are taken as `BUCKETS_USER` if set,
otherwise `user@host`, like the CLI.

## Try it with a demo repository

```bash
python3 scripts/make_demo_repo.py /tmp/demo           # canalgame (needs Pillow and a database)
python3 scripts/make_demo_repo.py /tmp/demo --flat    # narrowboat: no buckets in buckets
cargo run --manifest-path src-tauri/Cargo.toml -- /tmp/demo/canalgame
```

`--db-host`, `--db-name` and `--db-user` point the demo at a database of its
own (they are passed to `buckets init`).

canalgame has two top-level buckets (concept, engine), holders of two kinds
(texturing and modelling are disciplines; Act 1, Island Market and Lock 12 are
places, with Act 1 holding the other two), and seven work buckets that sit in
one to three holders each. Its fifteen expectations are in every state, some
delivered with files pinned to a commit; there are locks (some held by "sam"
and "maya") and uncommitted edits. narrowboat is a five-bucket pipeline with no
holders, for the flat map.

`BUCKETS_OPEN` starts the app on a given view, for demos and screenshots, e.g.
`BUCKETS_OPEN="view=map,level=files,select=brick"`,
`BUCKETS_OPEN="view=map,lens=discipline"` or
`BUCKETS_OPEN="bucket=brick,compare=Brick set"`.

On Wayland with an NVIDIA GPU, WebKitGTK fails with "Error 71 (Protocol
error)" unless explicit sync is off; the app sets `__NV_DISABLE_EXPLICIT_SYNC=1`
for itself in that case. The older workaround, `WEBKIT_DISABLE_DMABUF_RENDERER=1`,
still works but paints in software, which is slow on a 4K screen (about 20 fps
when zooming, against 60 with the GPU).

### Measuring

`BUCKETS_OPEN="view=map,level=groups,bench=1"` runs a benchmark inside the real
web view and prints `perf:` lines on stdout: time to the first map, time to
draw each level, and frame times for dragging, Ctrl+wheel zoom and scrolling.
`cargo run --release --example bench -- <repo>` times the backend calls (open,
board, files, history).

### Testing the UI

`node --test tests/` (from `buckets-desktop/`, no npm packages) loads `ui/` in
headless Chromium with a stand-in for the Tauri bridge that answers from
`tests/fixtures/canalgame.json`, and checks the app is drawn after start, with
and without `BUCKETS_OPEN`, and when the board fails to load. Set `CHROME=` if
neither `chromium` nor `google-chrome` is on `PATH`. `tests/e2e.py` drives the
real app through tauri-driver.
