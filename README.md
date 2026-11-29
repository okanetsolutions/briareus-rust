# Briareus for Windows (Rust)

A full-parity Rust port of Briareus for Windows, the native Win32 client for a Briareus server: sessions, pull requests,
issues, mail, SSH approvals and settings over the server's `/api/v1`. The UI is raw Win32 with Direct2D/DirectWrite via
Microsoft's [`windows`](https://crates.io/crates/windows) crate; the result is one statically linked `Briareus.exe`.

## Build and test

```
cargo build --workspace --release   # target\release\Briareus.exe
cargo test --workspace              # every suite
cargo test -p briareus-core         # the core alone
cargo clippy --workspace --all-targets
```

Requires the MSVC Rust toolchain (`x86_64-pc-windows-msvc`). The CRT is linked statically (`.cargo/config.toml`).
`crates/app/build.rs` compiles `crates/app/res/briareus.rc` (icon, manifest, dialogs, version) with the Windows SDK's
`rc.exe` when it finds one (set `RC` to point at it), and otherwise builds without resources and prints a warning.

## Releases and versions

Every push to `main` publishes a release, as the C client does: `.github/workflows/release.yml` bumps the minor
version of the workspace `Cargo.toml`, commits it as "Version x.y.0", tags `vx.y.0`, builds, runs the tests and
publishes `Briareus.exe` and `Briareus-windows-x64.zip`. The Rust client's versions start at 2.0.0, above the C
client's 1.x, and `Cargo.toml` is their one source: `build.rs` writes the executable's version resource from it. The app
updates itself from this repository's releases, never from the C client's.

**Tracing.** With `BRIAREUS_TRACE=1` set, the app writes request and screen timings (names only, never arguments or
tokens) to `%TEMP%\briareus-trace.log`.

**Long paths.** A checkout under a long path pushes build-script and test-binary paths past Windows' 260-character
limit, and link.exe fails (`LNK1104: cannot open file`). Point `CARGO_TARGET_DIR` at a short directory:

```
$env:CARGO_TARGET_DIR = "C:\t"     # PowerShell
set CARGO_TARGET_DIR=C:\t          # cmd
```

**Headless tests.** The app tests make real windows, dialogs and message boxes. The test binary puts every thread on a
desktop of its own (`crates/app/src/testing.rs`), so nothing shows on yours, takes the foreground or plays a sound. Set
`BRIAREUS_TEST_DESKTOP=0` to watch them on your own desktop. The tests save and remove fake tokens for `.invalid`
origins in Credential Manager, each named for its process, so parallel test runs do not collide.

## Layout

```
crates/core   briareus-core (lib briareus_core): domain logic, JSON, the client API and its WinHTTP transport
  src/<module>.rs   one file per C core/<module>.c; foo_internal.h content lives in its owner as pub(crate) items
  tests/<suite>.rs  one integration test file per C test suite; tests/fixtures holds the C fixtures
crates/app    briareus (bin Briareus): windows, screens, drawing
```

Dependencies flow from screens through the store to `briareus_core::api` and its transport. Strings are UTF-8 `String`
internally and UTF-16 only at Windows calls (`strutil::utf8_to_wide`, `strutil::wide_to_utf8`). The only dependencies
are `windows` and `windows-core`; JSON is the core's own `json::Json`, ported from `core/json.c` because the rest of the
code relies on its exact behaviour (insertion order, null-returning subscripts, byte-identical serialization).

Module naming follows the C, with one exception: `core/str.c` is `strutil`, since `str` would shadow the primitive.

## Port status

Everything is ported: every `core/` and `app/` module and screen family of the C client, with no stand-ins left.
Tests: 615 in the core (46 suites under `crates/core/tests`) and 640 in the app (65 suites under
`crates/app/src/tests` and the modules' own unit tests), 1255 in all.

## Differences from the C client

- **Notifications arrive after the callback.** A pane hands a child control's notification (EN_CHANGE) on once the
  screen's running callback returns, where the C handled it re-entrantly. Forms tell their own fills from typing by
  the Edit's modification flag instead of a `filling` flag.
- **A screen's id.** `ScreenRef::set_id` renames a screen after a form's first save (C `free(s->base.id)`);
  `current_id` follows it and `id()` keeps the one it was made with.
- **Saved-prompt owners.** The prompt picker reaches its owner through the owner's screen, or through a `Reach`
  function for the errand input dialog (C's `ctx` pointer).
- **`screens::open(kind)`** is a Rust registry: kinds whose C constructor needs a session, project or URL open as a
  placeholder there and are made with their own `new(..)`.
- **Strings.** UTF-8 inside, "" where the C kept NULL in the store.
- **Tests.** Confirmations use the message-box fallback (tests do not load TaskDialog); a few C checks have no Rust
  equivalent and are skipped with a note: allocator scans for wiped secrets, release and repaint counters, and a
  worker that fails to start.

## License

MIT; see [LICENSE](LICENSE).
