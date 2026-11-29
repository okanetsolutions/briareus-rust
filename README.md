# Briareus for Windows (Rust)

A full-parity Rust port of Briareus for Windows, the native Win32 client for a Briareus server: sessions, pull requests,
issues, mail, SSH approvals and settings over the server's `/api/v1`. The UI is raw Win32 with Direct2D/DirectWrite via
Microsoft's [`windows`](https://crates.io/crates/windows) crate; the result is one statically linked `Briareus.exe`.

## Build and test

```
cargo build --release        # target\release\Briareus.exe
cargo test                   # every suite
cargo test -p briareus-core  # the core alone
```

Requires the MSVC Rust toolchain (`x86_64-pc-windows-msvc`). The CRT is linked statically (`.cargo/config.toml`).
`crates/app/build.rs` compiles `crates/app/res/briareus.rc` (icon, manifest, dialogs, version) with the Windows SDK's
`rc.exe` when it finds one (set `RC` to point at it), and otherwise builds without resources and prints a warning.

A checkout under a long path can push build-script paths past Windows' 260-character limit (`LNK1104: cannot open
file`). Point `CARGO_TARGET_DIR` at a short directory in that case.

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

| Module | Status | Tests |
| --- | --- | --- |
| `strutil` (core/str.c) | ported | tests/strutil.rs |
| `json` | ported | tests/json.rs |
| `models` | ported | tests/models.rs |
| `api` (routes, validation, errors, Retry-After, WinHTTP, streams, uploads) | ported | tests/api.rs |
| `browser` | ported | tests/browser.rs |
| `saved_prompt` | ported | tests/saved_prompt.rs |
| `ssh_settings` | ported | tests/ssh_settings.rs |
| `mail_reply` | partial: needs mail.rs types for `same_account`, `writable`, `key` | tests/mail_reply.rs |
| every other core module | stub (`TODO(port)`) | |
| app | placeholder window | |

## License

MIT; see [LICENSE](LICENSE).
