# What is where

Everything is in `rust/src/`. Each file starts with a `//!` line saying what it
is for; this page is the map.

```
main.rs            starts the server (or the on-screen indicator)
server/            the tool layer, the same on every platform
  tools/           the tools, one file each
  tests/           their tests, over a fake backend
render/            tree and search output (pure functions)
backend.rs         the `Backend` trait: what a platform must provide
linux/             KDE Plasma and Hyprland
windows/           Windows
schemas.rs         tool names, descriptions and input schemas
```

## The way of a call

1. `server/protocol.rs` reads a JSON-RPC line and answers it.
2. `server/call.rs` runs the checks, calls the tool by name, and adds the notes
   after it.
3. The checks: `server/permission.rs` (allowlist, tiers, confirmation),
   `server/self_guard.rs` (not the agent's own terminal), `server/gate.rs`
   (the user is typing, or pressed stop).
4. `server/tools/<name>.rs` does the work, finding its element with
   `server/locate.rs` and `server/refs.rs`.
5. The platform does it: `linux/backend_impl.rs` or `windows/mod.rs`.
6. `server/observe.rs` and `server/surfaces.rs` say what changed or opened.

## I want to change ...

| ... | Look in |
|---|---|
| what a tool does | `server/tools/<name>.rs` |
| a tool's description or arguments | `schemas.rs` |
| which tools get which checks and notes | `server/tool_sets.rs` |
| which element a `query` picks | `render/locate.rs` (rules), `server/locate.rs` (ties, misses) |
| what `find` lists | `render/find.rs`, `render/query.rs` |
| how an element's line looks | `render/describe.rs`, `render/format.rs` |
| what `tree` leaves out | `render/walk.rs`, `render/chrome.rs` (a browser's bars) |
| role names and synonyms | `render/roles.rs` |
| ids like `[55]` and when they go stale | `server/refs.rs` |
| the allowlist file's format | `policy.rs` |
| when input pauses for the user | `takeover.rs`, `server/gate.rs`, `linux/takeover.rs` |
| waiting for a web page | `server/content.rs` |
| reusing an earlier read | `server/reads.rs` |
| "nothing sent" / "maybe sent" | `delivery.rs` |
| batch conditions and repeats | `flow.rs` (parsing), `server/tools/batch.rs` (running) |
| screenshots: size, encoding | `shot.rs` |

## Shared parts at the top level

| File | What |
|---|---|
| `policy.rs` | the allowlist file |
| `selfguard.rs` | what a terminal window shows of the agent's own client |
| `takeover.rs` | who has the keyboard and pointer, the user or the agent |
| `delivery.rs` | whether input reached the desktop |
| `flow.rs` | a batch's steps |
| `semantic.rs` | `act`'s verified actions |
| `launch_pick.rs` | the window a started app opened |
| `shot.rs`, `spill.rs` | screenshots; files only the user can read |
| `doctor.rs`, `update.rs`, `trace.rs` | setup summary, newer release, timings |

## `linux/`

| File | What |
|---|---|
| `mod.rs`, `backend_impl.rs` | `LinuxBackend`, and its `Backend` methods in the trait's order |
| `atspi.rs`, `roles.rs` | reading and acting through AT-SPI |
| `kwin.rs`; `hyprland.rs`, `hypr_windows.rs` | the compositors |
| `input.rs`, `paste.rs`, `clipboard.rs` | keyboard and pointer, typing, the clipboard |
| `focus.rs`, `hit_test.rs`, `geometry.rs` | focusing, the element at a point, boxes |
| `apps.rs`, `window_list.rs`, `launch.rs`, `file_dialog.rs` | apps, windows, starting, KDE's file dialog |
| `terminals.rs`, `konsole.rs` | what runs in a terminal, and its tabs |
| `takeover.rs` | the user's input and the stop shortcut |
| `shot.rs`, `image.rs` | screenshots |
| `indicator.rs`, `indicator_draw.rs`, `indicator_proc.rs` | the on-screen indicator |

## `windows/`

| File | What |
|---|---|
| `mod.rs` | `WindowsBackend` |
| `uia.rs`, `wm.rs`, `input.rs`, `clipboard.rs`, `launch.rs` | UI Automation, windows, input, clipboard, starting apps |
| `logic/` | the pure parts; their tests also run on Linux |

## Tests

`server/tests/<topic>.rs` run whole calls against `server/tests/fake.rs`;
`render/tests/<file>.rs` test the file of the same name. The rest are at the end
of the file they test. `tools/ci/kde_headless.sh` runs the server against a
real KWin in CI.

## Adding a tool

1. Its schema in `schemas.rs`.
2. `server/tools/<name>.rs` with a method on `Server`, and its line in
   `server/tools/mod.rs`.
3. Its arm in `call_body_once` (`server/call.rs`).
4. Its name in the lists of `server/tool_sets.rs` that apply.
5. A test in `server/tests/`.
