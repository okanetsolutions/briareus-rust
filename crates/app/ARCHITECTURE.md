# crates/app architecture

The Rust port of the C client's `app/`. One module per C file (`doc.c` -> `doc.rs`, `screen_pulls*.c` ->
`screens/pulls.rs` and private submodules, `project_files*.c` -> `project/files.rs`). C names lose their prefix where
the module or type carries it (`doc_text(doc, ..)` -> `doc.text(..)`, `store_call` -> `store::call`,
`app_show_detail` -> `app::show_detail`); C's `-1`/`NULL` is `None`; glyphs are `char`; strings are UTF-8, converted to
UTF-16 only at Win32 calls. Everything runs on the UI thread except store workers. Theme, store and DirectWrite state
are thread-local, so every test thread has its own.

## Screens (`screens/mod.rs`)
A screen is a type implementing `Screen` (the C `ScreenVTable`). Only `layout` is required; every other callback
defaults to the C's NULL slot. Callbacks get `&mut self` and `cx: &Cx`:
- `cx.pane()`, `cx.hwnd()` (the pane window, for `SetTimer` and child controls), `cx.relayout()`, `cx.header_changed()`.
- `cx.deliver(|s: &mut MyScreen, cx, value| ..)` wraps a completion so it reaches the screen only while it is alive.
  It is skipped after `destroy` and queued while one of the screen's callbacks is running.
- `flags()` returns `ScreenFlags { detachable, searchable, effective_visibility }`. `destroy(cx)` runs before drop:
  kill timers and destroy child windows there.
- Wrap a screen with `ScreenRef::new(Some("conversation:<id>"), MyScreen { .. })`. The id stops a repeated choice from
  reopening the same page. `ScreenRef` is an `Rc` whose equality is identity. `with(f)` runs `f` now (or returns
  `None` while the screen is busy), `with_as::<S, _>` downcasts, and `call(f)` runs `f` now or once the busy callback
  returns. `downgrade()` gives a `WeakScreen`.
- Re-entrancy: a callback may navigate away from its own screen. Removal never frees a running screen, and `destroy`
  is deferred until the callback returns.
- `set_id(id)` renames a screen once a form's new row is saved (C `free(s->base.id); s->base.id = ..`): `has_id` and
  `current_id` follow it, `id()` keeps the id it was made with.
- Registry: `ScreenKind` lists every C family. `screens::open(kind)` opens one through its argument-free constructor
  (a form with no row and no defaults). Kinds whose C constructor needs a session, project or URL open as
  `placeholder(kind, id)` there and are made with their own `new(..)`. `placeholder_screen_new()` is the empty detail
  (id "placeholder").

## Adding a screen
1. In `screens/<kind>.rs`, write the type and its `impl Screen`. Give `new` the C constructor's arguments, and call it
   from `screens::open` when it takes none. Split large families into private submodules (`screens/pulls/list.rs`)
   the way the C splits them into `*_internal.h` parts.
2. Store pending requests as `store::Slot` fields (`Option<RequestHandle>`). Dropping a handle cancels its request, so
   dropping the screen cancels everything it had pending.
3. Open pages with `app::show_detail`, `push_detail`, `push_from(cx.screen(), ..)` or `set_overlay`. Use
   `app::confirm`, `choose` and `alert` for questions, and `dialogs::*` for text input.
4. Use action numbers from 1000 up; doc.rs reserves 1..3. Header buttons and items share that action space.
5. Domain parsing belongs in core: call `briareus_core::<module>` directly. Call other families through their own
   entry points (`screens::pulls::pull_detail_new`, `screens::settings::settings_select_id`, ..), never a stand-in.
6. A saved-prompt library: `saved_prompts::PromptPicker::new(screen, as_owner, ..)` for a composer screen that
   implements `PromptOwner`, or `PromptPicker::dialog_new(window, reach, ..)` for a modal dialog, whose `Reach`
   runs the picker's completions with the dialog's state (see `dialogs::dialog_action_input`).

## Doc (`doc.rs`): layout once per width, paint, hit-test
`layout(cx, doc)` receives a doc already begun at the content width (`doc.width`). Items are stacked at the cursor
`doc.y`, and each stacking call advances it. Some calls do: `text(x, w, s, FontId, color, DT_*)`, `rich`
(inline Markdown), `markdown` (blocks, code copy, tables), `label`, `field_label(.., help)`, `notice`/`notice_box`,
`button(x, w, text, ButtonStyle, action, arg, enabled)`, `button_row(&[ButtonSpec])`, `segments`, `loading`,
`empty_state`, `labeled`, `badges(&[BadgeSpec])`, `section`, `rule`, `space`.
`box_begin(..)` + `box_end(box, pad)` wrap content in a rounded box, and `box_action` makes it a clickable row.
Explicit rectangles: `add(&RECT, Paint)`, `text_at`, `code_line`. Custom painting:
`doc.custom(x, w, h, Box::new(move |doc, item, cv, rc| ..), action, arg)`, which captures its own data; screens can
also stash data in `item.data` (`Box<dyn Any>`). Coordinates are content coordinates: x from the pane margin, y from
the page top. `item.text`/`tip` are what find, copy and tests see. Scrolling parts: `pin` (fixed header band),
`sticky` (a sidebar that follows the scroll), `region` (an independently scrolled column). Find, selection and
copying are built in; Ctrl+F only works on `searchable` screens. Standard actions: `ACTION_OPEN_LINK`,
`ACTION_COPY_CODE` (copies `item.copy`), `ACTION_TIP`. Shared rows (session, pull, issue, linked, label chips,
tabnav) are in `common.rs`; stat tiles, gauge and chart are in `stat_components.rs`.

## Canvas and theme
`theme()` returns the palette (a copy: `t.ink`, `t.accent`, ...). `px(n)` scales a 96-DPI length. `blend` mixes
colours, and `FontId` names the type styles. `tokens.rs` mirrors briareus-contracts' `briareus_tokens.h`; regenerate
it, never hand-edit. Measuring needs no canvas: `canvas::text_width`, `measure_text`, `font_height`, `textw_fit`.
Drawing goes through Canvas methods (Direct2D/DirectWrite), such as `cv.fill_rect`, `fill_round_rect`, `draw_line`,
`draw_text`, `draw_glyph`, `draw_status_dot` and `draw_picture`. `theme::draw_badge`/`draw_chip(None, ..)` measure
without drawing. Pictures: `picture::picture_decode` (WIC); `image_cache::get/shown/watch` for linked images.

## Panes and windows
A `Pane` (`pane.rs`) is a child window holding a stack of `ScreenRef`s. It owns the header, the doc, the footer,
scrollbars, find, selection, tooltips and carried items. Navigation:
`push`/`pop`/`pop_to_root`/`set_root(Option)`/`take_root`. `can_leave()` asks each screen's `can_leave` from the top
down. While a screen is on top it receives `visible(true)`, and `visible(false)` when covered or removed. Then
`destroy` runs and the screen is dropped. `relayout()` only marks the pane dirty; the next paint lays out
(`layout_now()` forces it). `header_changed()` is safe to call from the screen's own callbacks. `place(cx, content,
scroll_y)` positions child controls, using `pane.place_clipped` and `pane::pane_place_control`. `app.rs` (main.c)
owns the main window and its panes: pairing, sidebar, detail, panel, browser and overlay. On `WM_APP_STORE_CHANGED`
it shows the pairing screen, or projects plus the placeholder; it starts and stops `media` and repaints the sidebar's
foot on `WM_APP_MEDIA_CHANGED`. `detached.rs` moves `detachable` screens into windows
of their own (`detached::open/find/raise/close`). `app::push_from` keeps links inside such a window.

## Store and requests (`store.rs`)
`with_store(|s| ..)` reads the connection: `client`, `device`, `routes`, `cache` and the cooldowns screens keep
across navigation. Gate a feature on `store::supports("call_name")` (the route exists and this token's permission
allows it), `lists`, and `can_manage`. The lifecycle of a request:
1. **Submit.** `self.req = Some(store::call("op", args, 0, cx.deliver(|s: &mut Me, cx, req| { s.req = None; .. })))`.
   A token that may not make the call gets a 403 without a network call, delivered asynchronously like any result.
2. **Worker.** A thread runs `ApiClient::call` and sends the `Request` back through the thread's channel. It posts
   `WM_APP_REQUEST_DONE` to the main window, whose handler runs `store::dispatch()`.
3. **UI-thread completion.** `done` receives a `Request` with `ok`, `result: Option<Json>`, `error`, `tag`/`arg`.
   `req.error_text()`, `request_error_into(&mut slot, &req)` and `request_write_error_into` (which advises when the
   outcome is uncertain) build the messages. A 401 invalidates the credentials.
4. **Cancel on destroy.** Dropping the handle or calling `handle.cancel()` means `done` never runs.
   `store::is_pending(&slot)` tests a slot. Use `handle.detach()` for fire-and-forget calls.
Also available: `call_with(.., RequestOptions { tag, arg, background, completed })`, `transcribe`, `upload`,
`StoreStream::new(op, args)?` (read it on your own worker with `.read(&mut emit)`, and `.cancel()` from anywhere),
`async_run(work, done)` for any background work, `defer(f)` and `poll_delay_ms`. `common::Poller` does backoff
polling on a pane timer. Writes are never retried automatically.

## Testing a screen (`testing.rs`, `#[cfg(test)]`)
Tests live in `src/tests/<suite>_tests.rs`, ported from `tests/app_<suite>_tests.c`. Register each in
`src/tests/mod.rs`.
```rust
let f = ScreenFixture::new(routes);              // paired admin on https://example.com, stub transport
f.state().read_response = Some(json.into());     // GET answers; write_* for the rest; block_*/fail_write
let s = screens::pulls::new(..);
let pane = f.mount(&s);                          // hidden 900x2000 pane, s.set_pane (not pushed)
s.with(|s, cx| s.refresh(cx)); f.pump(1);        // run exactly one completion
let doc = testing::draw(&s);                     // lay out 800 wide
assert!(testing::find(&doc, "Title").is_some());
testing::click(&s, "Merge"); testing::select(&s, "row subject"); testing::action(&s, ACT_X, 0);
assert_eq!(f.writes(), 1); assert_eq!(f.state().method.as_deref(), Some("POST"));
testing::modal_answer(&s, ACT_DELETE, 0, IDOK, None); // runs the action and answers its dialog
```
`f.set_permission("read")`, `f.entered()`/`f.resume()` (hold a request in flight) and `f.wrap_transport(..)` (answers
per URL) cover the rest. For native footer controls, push the screen (`pane.set_root(Some(s))`) and paint the pane
(`RedrawWindow` with `RDW_UPDATENOW`).

The test process is headless: a CRT initializer makes a desktop of its own and a TLS callback moves every new thread
onto it before it has a window (`testing::headless()`; `BRIAREUS_TEST_DESKTOP=0` turns it off). Windows, dialogs and
message boxes there are real (visible, painted, answered by `modal_answer`) but never reach the user's screen or
foreground. Use `app::bring_forward` rather than `SetForegroundWindow` (tests skip it) and `app::quiet_style` for a
message box's style (tests drop its icon and sound). Code reading the real pointer takes it through a hook tests
replace (`sleep_mode::Hooks::cursor`), since the tests' desktop has none.

State that outlives a test thread is shared by every test, and Credential Manager by every test process of the user:
name what a test saves there with `testing::unique_origin(tag)`, and give a disk cache a directory of its own.
