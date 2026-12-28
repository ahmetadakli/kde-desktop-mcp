//! MCP tool definitions (names, descriptions, input schemas).

use serde_json::{Value as Json, json};

/// Input schema from (name, type, default): None is required, Some(null)
/// optional without a default.
fn schema(params: &[(&str, &str, Option<Json>)]) -> Json {
    let mut props = serde_json::Map::new();
    let mut required = Vec::new();
    for (name, kind, default) in params {
        let mut p = json!({ "type": kind });
        match default {
            Some(Json::Null) => {}
            Some(d) => {
                p["default"] = d.clone();
            }
            None => required.push(json!(name)),
        }
        props.insert(name.to_string(), p);
    }
    let mut s = json!({ "type": "object", "properties": props });
    if !required.is_empty() {
        s["required"] = Json::Array(required);
    }
    s
}

/// Tools that only read, marked `readOnlyHint` so clients may run them in parallel.
const READ_ONLY: [&str; 12] = [
    "apps",
    "windows",
    "doctor",
    "tree",
    "find",
    "get_text",
    "wait_for",
    "wait_idle",
    "screenshot",
    "pause",
    "clipboard_get",
    "cursor_position",
];

/// Tools that change something but destroy nothing: they raise, arrange or
/// start windows. Every other tool that is not read-only gets
/// `destructiveHint`: close_window, and the input tools, which can do
/// anything the user could (focus may click; a wheel changes a slider).
const NOT_DESTRUCTIVE: [&str; 3] = ["activate_window", "move_window", "launch"];

/// Input tools that take an optional `window` (title or app-name
/// substring): they activate the matching window first unless it is
/// already in front.
pub const WINDOW_TOOLS: [&str; 10] = [
    "act",
    "set_text",
    "focus",
    "click",
    "drag",
    "scroll",
    "key",
    "type_text",
    "mouse",
    "screenshot",
];

/// Input tools that report an `effect` line and take `observe` and
/// `settle_ms`: what to look at once the input settled.
pub const OBSERVE_TOOLS: [&str; 10] = [
    "act",
    "menu",
    "close_window",
    "set_text",
    "click",
    "drag",
    "scroll",
    "key",
    "type_text",
    "mouse",
];

/// Values of `observe`.
pub const OBSERVE_KINDS: [&str; 5] = ["none", "effect", "focus", "tree", "screenshot"];

/// Mouse buttons click, drag, mouse and hold take.
pub const BUTTONS: [&str; 3] = ["left", "right", "middle"];

/// Values of move_window's `state`.
pub const WINDOW_STATES: [&str; 3] = ["maximize", "minimize", "restore"];

/// Values of wait_for's `state`.
pub const WAIT_STATES: [&str; 4] = ["enabled", "focused", "checked", "selected"];

/// Values of file_dialog's `action`.
pub const DIALOG_ACTIONS: [&str; 2] = ["open", "save"];

/// Arguments that take one of a closed set of values, sent as an `enum`
/// (tool, argument, values). `observe` is added with OBSERVE_TOOLS.
const ENUMS: [(&str, &str, &[&str]); 7] = [
    ("click", "button", &BUTTONS),
    ("drag", "button", &BUTTONS),
    ("mouse", "button", &BUTTONS),
    ("hold", "button", &BUTTONS),
    ("move_window", "state", &WINDOW_STATES),
    ("wait_for", "state", &WAIT_STATES),
    ("file_dialog", "action", &DIALOG_ACTIONS),
];

/// Sent as `instructions` in the initialize result. Clients that load tool
/// schemas lazily show only this and the tool names at session start, so it
/// carries the workflow and the targeting rules that every tool shares. It
/// costs context in every session: keep it short.
pub const INSTRUCTIONS: &str = "\
Controls GUI apps on the user's desktop (KDE Plasma, Hyprland, Windows) through the \
accessibility tree, with real keyboard and mouse input.

Workflow:
- apps lists running apps. find (app + query) locates elements; act, click, focus, \
get_text, set_text and scroll take the target themselves. tree shows structure; find is \
cheaper. act also does check, uncheck, expand, collapse, select (+ `option`) and scroll_to, \
verified.
- Target: `id` from tree/find, or `app` + `query` (+ `role`): a visible element named \
`query` (case-insensitive), else one whose name or text has it; titles (window, tab, page) \
only if nothing else does or `role` names them. Ties favor the active window, a dialog, an \
operable element; input tools refuse other ties, listing ids. The reply starts with \
the element picked; a miss lists near or off-screen matches.
- batch runs steps in one call; with if, on_fail, repeat and stop_if a small \
procedure fits in one. Mark waits \"optional\": true and end with an observation step, or \
give the last input `observe`. A later step's `id`/`*_id` may be \"$N\": the element step \
N found or acted on.
- Input tools and screenshot take `window` (title or app substring) to bring that \
window to the front first. Without it, input fails while the user's terminal is in front.
- click, mouse and scroll take `modifiers`; hold keeps keys down.
- Retry input only if its reply says \"nothing sent\" (a stopped batch: its \
\"not sent\" steps); else look first.
- While the user types, input waits up to 2.5 s, then fails \"paused\" or \
\"interrupted\": pause ~2 s, then the rule above. \"stopped by the user\": \
stop and ask them; once they agree, a standalone activate_window call resumes input.
- After opening a page, wait_idle(app) waits for the load (not pause); a click, press \
or Enter on a web page waits for its change. wait_for: something \
that appears or goes away (gone=true), a state or a window; never as a sleep. \
tree(interactive=true) for large pages.
- `observe`=effect|focus|tree|screenshot on input tools reports what changed or adds that \
view. Menus an input opened (Linux: also lists, dialogs) come with ids (`opened:`). Failures \
end with the active window and focus.
- menu (app + path, e.g. \"File > Save As\") runs a menu entry.
- screenshot is a last resort; `marks`=true numbers elements for act by id, else pass its \
pixels to mouse (image_x/image_y); `region` zooms.

Allowlist: only apps in the user's allowlist file can be read, activated or sent input, and \
input only goes to an allowed active window. An app may be limited to a tier: view \
(read only) or click (no typing or keys). When a refusal says to, ask the user and retry with \
confirm: true only if they agree. Password fields are never read, and filled in only if the \
user allowed it. Only the user changes the file. If the setup seems \
broken (AT-SPI, input, KWin), run doctor.

Clients loading schemas on demand: load in one search: batch, find, \
act, activate_window, key, type_text, wait_for, wait_idle, screenshot, apps.";

/// Tools Claude Code loads with the session instead of deferring them
/// behind a tool search (`_meta` "anthropic/alwaysLoad"): the ones nearly
/// every desktop task starts with, so the first call needs no search turn.
/// The rest stay deferred, keeping the per-turn context small.
pub const ALWAYS_LOAD: [&str; 10] = [
    "batch",
    "find",
    "act",
    "activate_window",
    "key",
    "type_text",
    "wait_for",
    "wait_idle",
    "screenshot",
    "apps",
];

/// The `confirm` argument of tools that change something.
const CONFIRM: &str =
    "Only when a refusal asked for the user's confirmation and the user agreed to this exact call.";

/// Shared by the tools that take a target; the matching rules are in
/// INSTRUCTIONS.
const TARGET: &str = "\nTarget: `id` from tree/find, or `app` + `query` (+ `role`); rules in the server instructions. \
A `role` that names nothing is tried as its synonyms (row: table row, list item; textbox: entry, text). \
A tie left after them: input tools list the candidates' ids and send nothing; get_text reads the first.";

/// The `batch` description, before its examples (BATCH_EXAMPLES).
const BATCH_DESCRIPTION: &str = "Run tool calls in order in one round trip; prefer it whenever later steps
don't depend on reading a result, or only on a condition below. `steps` is a
list of {\"tool\": name, \"args\": {...}, \"optional\": bool}, e.g.
[{\"tool\": \"key\", \"args\": {\"combo\": \"ctrl+o\", \"window\": \"Kate\"}},
 {\"tool\": \"wait_for\", \"args\": {\"app\": \"kate\", \"query\": \"Open File\"}, \"optional\": true},
 {\"tool\": \"find\", \"args\": {\"app\": \"kate\", \"query\": \"File name\"}}].
Stops at the first failing step unless it is `optional`: then it is reported
as failed (optional) and the rest still runs. A stop says which steps sent
input and which are still to run: `stopped; sent: [1..2]; maybe sent: [3];
not sent: [4]`. Mark waits optional and end
with an observation step (find, get_text, screenshot). Give the first
input step `window` when input goes to an app. Ids from earlier tree/find work.
An `id`/`*_id` arg of \"$N\" is the element step N produced: find's first
hit, wait_for's match, the target of act/click/focus/get_text/set_text/
scroll, else the focus key/type_text report; e.g. {\"tool\": \"act\",
\"args\": {\"id\": \"$3\"}}. Input steps of one batch never interleave with
another call's.
Control flow (the whole batch is checked first; a mistake runs nothing):
- \"if\": COND on a step runs it only when COND holds, else `[N] skipped (if …)`.
- \"on_fail\": [steps] on a step run only if it failed; then the batch goes on.
  Not after a refusal (allowlist, declined confirmation, the user taking over):
  `[N.on_fail] not run (refused)`.
- {\"repeat\": {\"steps\": [...], \"until\": TEST, \"max\": 10}} runs its steps until
  TEST holds on the last of them, checked after each run; fails after `max` runs (1-20).
  Its input steps, and those a COND tests, let the app react (<=150 ms) before replying.
- {\"stop_if\": COND} ends the batch there, successfully, if COND holds.
COND is {\"step\": N, TEST} on an earlier step. TEST is \"ok\": bool (succeeded),
\"found\": bool (succeeded with an element; find: had a match) or
\"contains\": \"text\" (its reply, any case). A skipped step meets no COND.
N and \"$N\" count top-level steps only; for a repeat, they mean its last step
in the latest run.
Steps in repeat and on_fail take only tool, args, optional.";

/// The examples of the `batch` description (checked by a test).
pub const BATCH_EXAMPLES: [&str; 2] = [
    r#"[{"repeat": {"steps": [{"tool": "scroll", "args": {"app": "dolphin", "query": "Reports", "role": "list"}},
   {"tool": "wait_idle", "args": {"app": "dolphin", "quiet_ms": 150}},
   {"tool": "find", "args": {"app": "dolphin", "query": "report.pdf"}}], "until": {"found": true}}},
 {"tool": "click", "args": {"id": "$1"}}]"#,
    r#"[{"tool": "act", "args": {"app": "kate", "query": "Save", "window": "Kate"}},
 {"tool": "wait_for", "args": {"app": "kate", "query": "Overwrite", "timeout_ms": 1500}, "optional": true},
 {"tool": "act", "args": {"app": "kate", "query": "Overwrite"}, "if": {"step": 2, "found": true}}]"#,
];

pub fn tools() -> Json {
    let target = |extra: &[(&'static str, &'static str, Option<Json>)]| {
        let mut p: Vec<(&str, &str, Option<Json>)> = vec![
            ("id", "integer", Some(Json::Null)),
            ("app", "string", Some(Json::Null)),
            ("query", "string", Some(Json::Null)),
            ("role", "string", Some(Json::Null)),
        ];
        p.extend(extra.iter().cloned());
        schema(&p)
    };
    let d = |text: &str| format!("{text}{TARGET}");
    let t = |name: &str, desc: &str, input: Json| {
        json!({
        "name": name, "description": desc, "inputSchema": input })
    };
    let mut batch_schema = schema(&[("steps", "array", None)]);
    let cond = "{\"step\": N, \"ok\"|\"found\": bool or \"contains\": \"text\"} on an earlier step";
    batch_schema["properties"]["steps"]["items"] = json!({
        "type": "object",
        "properties": {
            "tool": { "type": "string" },
            "args": { "type": "object" },
            "optional": { "type": "boolean", "default": false },
            "if": { "type": "object", "description": format!("Run only if {cond} holds.") },
            "on_fail": {
                "type": "array",
                "items": { "type": "object" },
                "description": "Steps run only if this one failed; then the batch goes on.",
            },
            "repeat": {
                "type": "object",
                "description": "Instead of tool: {\"steps\": [...], \"until\": {\"found\": true}, \"max\": 10}.",
            },
            "stop_if": {
                "type": "object",
                "description": format!("Alone, instead of tool: end the batch successfully if {cond} holds."),
            },
        },
    });
    let mut list = json!([
        t(
            "apps",
            "List running applications: allowed ones with their titled top-level windows\n(the active one marked), blocked ones by name on one line.",
            schema(&[])
        ),
        t(
            "tree",
            "Return the accessibility tree as `[id] role \"name\" text=… {states} actions=…`,\none space of indent per level. `text=` shows up to 80 characters, line breaks\nas \\n; `…` after its closing quote means it goes on (get_text reads all).\nActions the role implies (a link's jump, a\nbutton's press, a tab's switch, a section's click) are omitted;\n`actions=none` marks a button or link without any. Nameless wrappers are left\nout (their children lifted), as are text nodes repeating their parent's line. Runs of sibling leaves with the same role and\nactions share a line: `list item ×3: [8] \"a\" [9] \"b\" [10] \"c\"`.\nPass `app` (name from `apps`) for its windows, or `root_id` to expand a subtree.\nWith `document`=true only the page of `app`'s active window is listed: in a\nbrowser, the current tab's web page without the tabs and toolbars.\nTo locate something, `find` is cheaper; to act on a named element, pass\n`app` + `query` to act/click/focus directly.\n`interactive`=true lists only what can be operated (actions, editable,\nselectable, checkable, expandable, focusable named rows and cells), each\nunder its nearest named ancestor.\nA reply over `max_chars` (0 = no cap) or `max_nodes` ends with\n`… N more nodes; continue with tree(…, after=ID)`: repeat that call for the\nnext part. `to_file`=true writes the tree (`max_nodes` default 3000) to a\nprivate file and replies with its path, first lines and that line if cut; its ids work.\n`screenshot`=true also returns the image of the app's window\nwhen it is the active one.",
            schema(&[
                ("app", "string", Some(json!(""))),
                ("root_id", "integer", Some(json!(0))),
                ("max_depth", "integer", Some(json!(12))),
                ("max_nodes", "integer", Some(json!(300))),
                ("max_chars", "integer", Some(json!(20000))),
                ("include_hidden", "boolean", Some(json!(false))),
                ("document", "boolean", Some(json!(false))),
                ("interactive", "boolean", Some(json!(false))),
                ("after", "integer", Some(Json::Null)),
                ("to_file", "boolean", Some(json!(false))),
                ("screenshot", "boolean", Some(json!(false))),
            ])
        ),
        t(
            "find",
            "Search an allowed app for elements whose name or text contains `query`\n(case-insensitive); `role` alone (no query) lists the elements of that role. Optionally filter by role as tree shows it (case, spaces aside;\none that names nothing is tried as its synonyms: row, cell, button, textbox,\ndropdown, tab…, and the reply says which matched); with `role`, the role name\nis searched too. Window, tab and page titles (frame,\nwindow, page tab, document web) are listed after all other matches. Without\nany, elements holding every word of `query` (any order, accents aside) are.\nWith no visible match, lists matches scrolled out of the page's view (act\nand get_text work on them), else the elements with the closest names.\nLines read as in tree (actions the role implies omitted). Usually cheaper\nthan tree.",
            schema(&[
                ("query", "string", Some(Json::Null)),
                ("app", "string", None),
                ("role", "string", Some(json!(""))),
                ("max_results", "integer", Some(json!(30)))
            ])
        ),
        t(
            "act",
            &d(
                "Perform an accessibility action on an element (default: its first action,\nusually click/press/invoke). Use the action names listed by tree/find (a role's usual action,\ne.g. a button's press or a link's jump, is not listed but is the default).\nshowContextMenu is never the default.\nVerified actions, preferred over toggling or clicking: `action` check, uncheck,\nexpand, collapse (already so: \"nothing sent\"), toggle; `option` (with action\nselect, or alone) picks the entry with that label in a combo box, list, tab list\nor menu button, without opening it where it can; scroll_to brings an element\nscrolled out of view (an id from a miss list) into view, else turns the wheel\nover its list (the pointer moves). Each reads the state back: the reply gives\nit, or fails saying what was sent and what it reads instead.\nThe effect line says when the active window or the web page changed (or the\npage still loads: wait_idle before reading it); a menu, combo box\nlist or dialog the action opened follows with its entries' ids (opened: …;\nLinux; Windows: menus)."
            ),
            target(&[
                ("action", "string", Some(json!(""))),
                ("option", "string", Some(Json::Null)),
            ])
        ),
        t(
            "set_text",
            &d(
                "Replace the contents of an editable text element, then read it back:\nthe reply says \"verified\" (with the value when the field formatted it or\ndropped characters it does not take), or fails with what it holds instead.\nRefused on a password field unless the\nuser allowed it in the allowlist (then it is not read back)."
            ),
            target(&[("text", "string", None)])
        ),
        t(
            "get_text",
            &d(
                "Read the text of an element (documents, fields, labels). A web page or\nother container gives the text of everything in it, in reading order.\nAt most `limit` characters from `offset`; a cut reply ends saying which\noffset reads on. To locate one thing on a long page, find is cheaper.\nPassword fields are never read (tree and find show no text for them either)."
            ),
            target(&[
                ("limit", "integer", Some(json!(10000))),
                ("offset", "integer", Some(json!(0))),
            ])
        ),
        t(
            "focus",
            &d(
                "Move keyboard focus to an element. Tries the accessibility focus request\nfirst, then a real click on the element's centre (the element's window must\nbe active). Reports which method worked."
            ),
            target(&[])
        ),
        t(
            "click",
            &d(
                "Real pointer click on an element's centre, for elements without actions.\nThe element's window must be active. `clicks`: 2 = double,\n3 = triple (select a line). `modifiers` are held\nduring the click, e.g. [\"ctrl\"] to add to a selection, [\"shift\"] for a\nrange. A menu, combo box list or dialog the click opened is listed with its\nentries' ids (opened: …; Linux; Windows: menus); a right click, or one on a combo box or menu\nentry, waits up to 150 ms for one to show."
            ),
            target(&[
                ("button", "string", Some(json!("left"))),
                ("clicks", "integer", Some(json!(1))),
                ("modifiers", "array", Some(Json::Null)),
            ])
        ),
        t(
            "scroll",
            &d(
                "Scroll the wheel over an element (a list, a page, a panel): `amount`\nnotches, positive = down. `modifiers` are held while scrolling, e.g.\n[\"ctrl\"] to zoom. The element's window must be active."
            ),
            target(&[
                ("amount", "integer", Some(json!(3))),
                ("modifiers", "array", Some(Json::Null)),
            ])
        ),
        t(
            "drag",
            "Press a mouse button, move in steps, release: drag and drop, sliders,\nselections, splitters. Each end is `from_id`/`to_id` (an element's centre,\nids from tree/find) or `from_x`/`from_y` and `to_x`/`to_y`: screen\ncoordinates, or pixels of the last screenshot with `image`=true. The\nactive window must belong to an allowed app.",
            schema(&[
                ("from_id", "integer", Some(Json::Null)),
                ("from_x", "integer", Some(Json::Null)),
                ("from_y", "integer", Some(Json::Null)),
                ("to_id", "integer", Some(Json::Null)),
                ("to_x", "integer", Some(Json::Null)),
                ("to_y", "integer", Some(Json::Null)),
                ("image", "boolean", Some(json!(false))),
                ("button", "string", Some(json!("left"))),
            ])
        ),
        t(
            "wait_for",
            "Wait until an element matching `query` (+ `role`) is visible in `app`, or with\n`gone`=true until none is; checks every 50 ms up to `timeout_ms` (at most\n600000 = 10 minutes; a larger value is cut and the reply says so). Use instead\nof polling with tree/find after an action that takes time (a dialog, a load, a\nlong build or download). Matches like act's `query`, except that window, tab\nand page titles (frame, window, page tab, document web), which name a page\nbefore it has loaded, match only when `role` names that role. `state`: the element must\nalso have it (with `gone`: until it no longer\ndoes). `window` instead of `query`: wait for a window of an allowed app\n(`app`, if given) whose title or app name contains it to open, or with\n`gone` to close. To just wait a fixed time, use pause, not a query that\nnever matches.",
            schema(&[
                ("app", "string", Some(Json::Null)),
                ("query", "string", Some(Json::Null)),
                ("role", "string", Some(json!(""))),
                ("state", "string", Some(Json::Null)),
                ("window", "string", Some(Json::Null)),
                ("gone", "boolean", Some(json!(false))),
                ("timeout_ms", "integer", Some(json!(5000)))
            ])
        ),
        t(
            "wait_idle",
            "Wait until `app` stops changing: no change in its accessibility tree\n(elements added or removed, names, text) for `quiet_ms`, and no page still\nloading from the network; at most `timeout_ms` (fails when it never\nsettles). After opening a URL or a link, use it instead of a fixed pause or\nwaiting for a title: it returns as soon as the page is loaded, with the\nactive window's title. Cheaper than polling with tree or screenshots.",
            schema(&[
                ("app", "string", None),
                ("quiet_ms", "integer", Some(json!(300))),
                ("timeout_ms", "integer", Some(json!(10000)))
            ])
        ),
        t(
            "pause",
            "Sleep for `ms` milliseconds (at most 600000 = 10 minutes), e.g. to let an\nanimation or video play. When waiting for something visible to appear or go\naway, use wait_for instead: it returns as soon as that happens.",
            schema(&[("ms", "integer", None)])
        ),
        t(
            "key",
            "Press a key or chord in the active window, e.g. \"ctrl+s\", \"alt+tab\", \"enter\",\n\"f5\", \"left\". Only sent when the active window belongs to an allowed app.\nThe reply names the element that has focus afterwards, and a menu or dialog\nit opened with its entries' ids (opened: …; Linux; Windows: menus); keys that usually open one\n(menu, shift+f10, f10, alt+letter, alt+down, ctrl+o/s/p/w/q) wait up to\n150 ms for it. For a slower dialog use wait_for.",
            schema(&[
                ("combo", "string", None),
                ("repeat", "integer", Some(json!(1)))
            ])
        ),
        t(
            "type_text",
            "Type text into the focused element of the active window. Works with any\nkeyboard layout and Unicode. A trailing newline is pressed as Enter (it submits\nan address bar or search box); newlines inside the text stay text.\nThis may paste through the clipboard; what it\nheld is put back afterwards (the reply names what could not be). The reply names the focused element and warns when it is not an\neditable field; nothing is sent while a button, link, label or page section\nhas focus. Refused while a password field has focus, unless the user\nallowed it in the allowlist.",
            schema(&[("text", "string", None)])
        ),
        t(
            "clipboard_get",
            "Read the clipboard as text, at most `limit` characters (the reply says\nwhen it was cut). Only works while an allowed app's window is active, since\nthe clipboard may hold anything the user copied. Says so instead when it\nholds no text (an image, files) or a password marked by a password manager.\nLinux and Windows.",
            schema(&[("limit", "integer", Some(json!(20000)))])
        ),
        t(
            "clipboard_set",
            "Put `text` on the clipboard, e.g. to paste it later with key ctrl+v or to\nhand it to the user. Only while an allowed app's window is active. Linux\nand Windows.",
            schema(&[("text", "string", None)])
        ),
        t(
            "mouse",
            "Fallback pointer input: move, then click (`clicks`=0 to only move, 2 =\ndouble, 3 = triple) and/or scroll (positive\n= down), with `modifiers` (ctrl, shift, alt, meta) held meanwhile. Give\neither screen coordinates `x`/`y`, or `image_x`/`image_y`: a pixel\nposition in the last screenshot, converted to the screen for you (window\nposition and display scaling included). With a button held (hold), a move\ndrags. The reply names the element under it with an id. A right click lists the menu it\nopened with ids (opened: …; Linux; Windows: menus).",
            schema(&[
                ("x", "integer", Some(Json::Null)),
                ("y", "integer", Some(Json::Null)),
                ("image_x", "integer", Some(Json::Null)),
                ("image_y", "integer", Some(Json::Null)),
                ("button", "string", Some(json!("left"))),
                ("clicks", "integer", Some(json!(1))),
                ("scroll", "integer", Some(json!(0))),
                ("modifiers", "array", Some(Json::Null)),
            ])
        ),
        t(
            "hold",
            "Press a key, chord or mouse button and leave it down across calls\n(`down`=true), or release it (`down`=false): `key` e.g. \"shift\" or\n\"ctrl+alt\", or `button` left/right/middle (at the cursor; move it with\nmouse clicks=0 first, and later moves drag). Held keys apply to all input\nthat follows. Every input reply ends with what is still held (\"held:\nshift\"). down=false alone releases everything. A failed or cancelled call\nand the server's exit release everything too.",
            schema(&[
                ("key", "string", Some(Json::Null)),
                ("button", "string", Some(Json::Null)),
                ("down", "boolean", Some(json!(true))),
            ])
        ),
        t(
            "cursor_position",
            "Where the mouse cursor is, in the screen coordinates mouse takes (KDE:\nfrom KWin; Hyprland: cursorpos; Windows: GetCursorPos).",
            schema(&[])
        ),
        t(
            "activate_window",
            "Bring an allowed app's window to the front by title or app-name substring\n(`query`), or with `terminal` the window whose terminal runs a command or\nis in a directory containing it (as listed by windows; KDE). Konsole shows\nthat tab. Input tools' `window` takes \"terminal:<what>\" too.\nAfter the user pressed the stop shortcut, this call (not as a batch step)\nresumes input: only do it once the user agreed.",
            schema(&[
                ("query", "string", Some(Json::Null)),
                ("terminal", "string", Some(Json::Null)),
            ])
        ),
        t(
            "windows",
            "List windows of allowed apps with their position and size in screen\ncoordinates, active/maximized/minimized state, output and virtual desktop\n(Hyprland: workspace), after the screens (name, geometry, scale) and the\ndesktops (number, name, the current one). Terminal windows also list each\ntab's pseudo-terminal with its foreground command and directory. `query`\nfilters by title or app name. KDE Plasma, Hyprland and Windows (no virtual\ndesktops there).",
            schema(&[("query", "string", Some(json!("")))])
        ),
        t(
            "move_window",
            "Move and/or resize the first window (Windows: the active one if it\nmatches, else the topmost) of an allowed app whose title or app name\ncontains `query` (`x`/`y`/`width`/`height` in screen coordinates;\nomitted ones stay), set `state` to maximize, minimize or restore, and/or\nmove it to virtual desktop `desktop` (number or name as windows lists them;\nHyprland: a workspace, created when the number is new; the view stays).\nReplies with the new geometry. KDE Plasma, Hyprland (there a tiled window\nis floated to move or resize it; minimize parks it on the special workspace\nspecial:minimized) and Windows (without `desktop`).",
            schema(&[
                ("query", "string", None),
                ("x", "integer", Some(Json::Null)),
                ("y", "integer", Some(Json::Null)),
                ("width", "integer", Some(Json::Null)),
                ("height", "integer", Some(Json::Null)),
                ("state", "string", Some(Json::Null)),
                ("desktop", "string", Some(Json::Null)),
            ])
        ),
        t(
            "close_window",
            "Close the one window of an allowed app whose title or app name contains\n`query` (more matches: an error listing them), as its close button does:\nthe app may still ask to save changes: the reply then lists that dialog\nwith its buttons' ids. Needs\nthe user's consent: ask them, then pass `confirm`=true. KDE Plasma,\nHyprland and Windows.",
            schema(&[
                ("query", "string", None),
                ("confirm", "boolean", Some(json!(false))),
            ])
        ),
        t(
            "menu",
            "Use an app's menu bar by labels, in one call: `path` is a list\n([\"File\", \"Save As…\"]) or one string (\"File > Save As\"), in the app's\nlanguage. Labels match case-insensitively, without & or _ markers or a\ntrailing ellipsis; a unique part is enough. The last entry's action runs\n(the reply lists a dialog it opened, with ids). Without `path`, lists the top\nlevel; a path ending at a submenu lists its entries with ids instead.\nWorks on the active window's menu bar even when hidden behind a\nhamburger button (KDE apps). Firefox lists a menu's entries only while\nit is open: open it with key (e.g. alt+f) first.",
            schema(&[("app", "string", None), ("path", "array", Some(Json::Null)),])
        ),
        t(
            "launch",
            "Start an allowed app (`app` as named by apps, e.g. \"kate\") with optional\n`args` (a list, no shell), resolved through its .desktop file or PATH\n(Windows: App Paths, PATH, System32 or a Store app), and wait up to\n`wait_ms` (at most 60000) until its window appears. Replies with the window\nas windows prints it; finds windows a running instance opens\n(single-instance apps such as firefox or kate) too. 0 = do not wait.\nWorks on KDE Plasma, Hyprland and Windows.",
            schema(&[
                ("app", "string", None),
                ("args", "array", Some(Json::Null)),
                ("wait_ms", "integer", Some(json!(15000))),
            ])
        ),
        t(
            "file_dialog",
            "Fill in the file Open/Save dialog in front: write `path` (absolute or\n~/…) into its file name field, press its default button and wait up to\n`timeout_ms` for it to close. Works on an allowed app's own KDE dialog and\non the desktop portal's dialog (a browser's upload or download) when it\nbelongs to an allowed app's window; nothing else in the portal is reachable.\nOn Windows: an allowed app's common Open/Save As dialog.\nFor `action`=\"open\" the path must exist; for \"save\" its folder must.\nOpen the dialog first (e.g. the page's upload button), then call this.\nKDE Plasma and Windows; it never confirms overwriting a file.",
            schema(&[
                ("path", "string", None),
                ("action", "string", Some(json!("open"))),
                ("timeout_ms", "integer", Some(json!(5000))),
            ])
        ),
        t(
            "doctor",
            "Check the setup in one report: version, allowlist (each app's tier, the\nconfirm list, password fields), which running apps are allowed or blocked, the session, AT-SPI, the virtual keyboard and\npointer, KWin scripting, screens and the screenshot path. Run it first\nwhen tools fail in ways that look like a broken installation. Its last line\nis JSON: failed, blockers, next_step.",
            schema(&[])
        ),
        t(
            "screenshot",
            "Last resort only: capture the active window (or `window`'s, on KDE in place). The image comes back in the\nreply (JPEG when much smaller than PNG), shrunk so its longer side is at\nmost `max_size` px (up to 2576); `inline`=false instead saves a PNG and returns only\nits path (`save_to`: a new .png path in a folder of yours under home). Prefer tree/find; they also list web page popups and\nmenus. `marks`=true draws the ids of visible interactive elements on it\n(and lists them) for act/click by id; else pass a pixel position to mouse\nas image_x/image_y. To read small text, zoom: `region`=[x, y, w, h]\nin pixels of the last screenshot captures again and returns just that part\nat up to full resolution, or `id` just that element; image_x/image_y then refer to the zoomed image.",
            schema(&[
                ("max_size", "integer", Some(json!(1024))),
                ("inline", "boolean", Some(json!(true))),
                ("save_to", "string", Some(Json::Null)),
                ("region", "array", Some(Json::Null)),
                ("marks", "boolean", Some(json!(false))),
                ("id", "integer", Some(Json::Null)),
            ])
        ),
        t(
            "batch",
            &format!(
                "{BATCH_DESCRIPTION}\nScroll until a file shows, then click it:\n{}\n\
                 Click Save; if asked to overwrite, confirm:\n{}",
                BATCH_EXAMPLES[0], BATCH_EXAMPLES[1]
            ),
            batch_schema
        ),
    ]);
    for tool in list.as_array_mut().unwrap() {
        if tool["name"] == "launch" {
            tool["inputSchema"]["properties"]["args"]["items"] = json!({ "type": "string" });
        }
        if let Some(m) = tool["inputSchema"]["properties"].get_mut("modifiers") {
            m["items"] = json!({ "type": "string", "enum": ["ctrl", "shift", "alt", "meta"] });
        }
        if tool["name"] == "menu" {
            tool["inputSchema"]["properties"]["path"] = json!({
                "type": ["array", "string"],
                "items": { "type": "string" },
            });
        }
        if tool["name"] == "move_window" {
            tool["inputSchema"]["properties"]["desktop"]["type"] = json!(["string", "integer"]);
        }
        if WINDOW_TOOLS.contains(&tool["name"].as_str().unwrap()) {
            tool["inputSchema"]["properties"]["window"] = json!({
                "type": "string",
                "description": "Title or app-name substring: activate that window first unless it is already in front."
            });
        }
        if tool["name"] == "doctor" {
            tool["outputSchema"] = crate::doctor::output_schema();
        }
        if tool["name"] == "screenshot" {
            tool["inputSchema"]["properties"]["region"]["items"] = json!({ "type": "number" });
            tool["inputSchema"]["properties"]["region"]["description"] = json!(
                "[x, y, width, height] in pixels of the last screenshot: zoom into that part."
            );
        }
        if OBSERVE_TOOLS.contains(&tool["name"].as_str().unwrap()) {
            let props = &mut tool["inputSchema"]["properties"];
            props["observe"] = json!({
                "type": "string",
                "enum": OBSERVE_KINDS,
                "default": "none",
                "description": "After the input settled, also report: effect (one line: changed / no visible change / window changed / page changed, loading), focus (plus the focused element), tree (plus a compact tree of the active window, or of `app`'s), or screenshot (plus an inline image). none (default) adds no effect line or view (click, key, mouse and type_text still list a menu they opened, on Linux also a dialog, at no cost there when none did); act, menu and close_window report the effect line, and what opened, by default."
            });
            props["settle_ms"] = json!({
                "type": "integer",
                "default": 150,
                "description": "Longest wait for the app to react before the effect line and observation; ends early once it changed. After a press, a left click or Enter on a web page (Linux): longest wait for the page to change and settle (default there 1500; 0: no wait)."
            });
        }
        let name = tool["name"].as_str().unwrap().to_string();
        let name = name.as_str();
        for (_, arg, values) in ENUMS.iter().filter(|(t, ..)| *t == name) {
            tool["inputSchema"]["properties"][arg]["enum"] = json!(values);
        }
        if READ_ONLY.contains(&name) {
            tool["annotations"] = json!({ "readOnlyHint": true });
        } else {
            // MCP assumes a tool that is not read-only may be destructive;
            // say which ones only arrange or start things.
            tool["annotations"] = json!({
                "readOnlyHint": false,
                "destructiveHint": !NOT_DESTRUCTIVE.contains(&name),
            });
        }
        if !READ_ONLY.contains(&name) && name != "batch" {
            tool["inputSchema"]["properties"]["confirm"] = json!({
                "type": "boolean",
                "description": CONFIRM
            });
        }
        if ALWAYS_LOAD.contains(&name) {
            tool["_meta"] = json!({ "anthropic/alwaysLoad": true });
        }
    }
    list
}

/// Whether `name` is one of the tools.
pub fn is_tool(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            tools()
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["name"].as_str().map(String::from))
                .collect()
        })
        .iter()
        .any(|n| n == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instructions_stay_short() {
        // Every session pays for them: keep them under 3000 characters.
        let n = INSTRUCTIONS.chars().count();
        assert!(n < 3000, "INSTRUCTIONS has {n} characters");
    }

    #[test]
    fn the_common_tools_load_up_front() {
        let list = tools();
        let names: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for name in ALWAYS_LOAD {
            assert!(names.contains(&name), "{name} is no tool");
        }
        for tool in list.as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let up = tool["_meta"]["anthropic/alwaysLoad"] == json!(true);
            assert_eq!(up, ALWAYS_LOAD.contains(&name), "{name}");
        }
    }

    #[test]
    fn only_reading_tools_are_marked_read_only() {
        let list = tools();
        for tool in list.as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let ro = tool["annotations"]["readOnlyHint"] == json!(true);
            assert_eq!(ro, READ_ONLY.contains(&name), "{name}");
            let c = tool["inputSchema"]["properties"]["confirm"]["type"] == json!("boolean");
            assert_eq!(c, !ro && name != "batch", "{name} confirm");
            let destructive = tool["annotations"]["destructiveHint"] == json!(true);
            assert_eq!(
                destructive,
                !ro && !NOT_DESTRUCTIVE.contains(&name),
                "{name} destructive"
            );
            // wait_for's `window` is what it waits for, not one to activate.
            let w = tool["inputSchema"]["properties"]["window"]["description"].is_string();
            assert_eq!(w, WINDOW_TOOLS.contains(&name), "{name} window");
            let o = tool["inputSchema"]["properties"]["observe"]["type"] == json!("string");
            assert_eq!(o, OBSERVE_TOOLS.contains(&name), "{name} observe");
        }
        let names: Vec<_> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        for name in READ_ONLY.iter().chain(&NOT_DESTRUCTIVE) {
            assert!(names.contains(&json!(name)), "{name} missing");
        }
        let close = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "close_window")
            .unwrap();
        assert_eq!(close["annotations"]["destructiveHint"], json!(true));
    }

    /// JSON Schema types a property may name.
    const TYPES: [&str; 6] = ["string", "integer", "number", "boolean", "array", "object"];

    /// Whether `v` has JSON Schema type `kind`.
    fn has_type(v: &Json, kind: &str) -> bool {
        match kind {
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "array" => v.is_array(),
            "object" => v.is_object(),
            _ => false,
        }
    }

    #[test]
    fn every_tool_has_a_description_annotations_and_a_sound_schema() {
        let list = tools();
        let mut names = std::collections::HashSet::new();
        for tool in list.as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            assert!(names.insert(name), "{name} twice");
            assert!(
                !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
            let desc = tool["description"].as_str().unwrap_or("");
            assert!(desc.trim().len() > 20, "{name}: no description");
            let ann = &tool["annotations"];
            assert!(ann["readOnlyHint"].is_boolean(), "{name}: readOnlyHint");
            if ann["readOnlyHint"] == json!(false) {
                assert!(
                    ann["destructiveHint"].is_boolean(),
                    "{name}: destructiveHint"
                );
            }
            let schema = &tool["inputSchema"];
            assert_eq!(schema["type"], "object", "{name}");
            let props = schema["properties"].as_object().unwrap();
            for req in schema["required"].as_array().into_iter().flatten() {
                let req = req.as_str().unwrap();
                assert!(
                    props.contains_key(req),
                    "{name}: required {req} not a property"
                );
                assert!(
                    props[req].get("default").is_none(),
                    "{name}.{req}: required with a default"
                );
            }
            for (arg, p) in props {
                let kinds: Vec<&str> = match &p["type"] {
                    Json::String(k) => vec![k.as_str()],
                    Json::Array(ks) => ks.iter().map(|k| k.as_str().unwrap()).collect(),
                    other => panic!("{name}.{arg}: type {other}"),
                };
                assert!(
                    kinds.iter().all(|k| TYPES.contains(k)),
                    "{name}.{arg}: {kinds:?}"
                );
                if kinds.contains(&"array") {
                    assert!(p["items"].is_object(), "{name}.{arg}: array without items");
                }
                if let Some(d) = p.get("default") {
                    assert!(
                        kinds.iter().any(|k| has_type(d, k)),
                        "{name}.{arg}: default {d}"
                    );
                }
                if let Some(values) = p.get("enum") {
                    let values = values.as_array().unwrap();
                    assert!(!values.is_empty(), "{name}.{arg}: empty enum");
                    for v in values {
                        assert!(kinds.iter().any(|k| has_type(v, k)), "{name}.{arg}: {v}");
                    }
                    if let Some(d) = p.get("default") {
                        assert!(values.contains(d), "{name}.{arg}: default {d} not in enum");
                    }
                }
            }
        }
    }

    #[test]
    fn closed_sets_of_values_are_enums() {
        let list = tools();
        let by_name = |n: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == n)
                .unwrap_or_else(|| panic!("{n} is no tool"))
        };
        for (tool, arg, values) in ENUMS {
            let p = &by_name(tool)["inputSchema"]["properties"][arg];
            assert_eq!(p["enum"], json!(values), "{tool}.{arg}");
        }
        for tool in OBSERVE_TOOLS {
            let p = &by_name(tool)["inputSchema"]["properties"]["observe"];
            assert_eq!(p["enum"], json!(OBSERVE_KINDS), "{tool}.observe");
        }
    }

    #[test]
    fn the_tool_list_is_the_same_every_time() {
        // Clients cache it, and a prompt cache breaks on any change: the
        // order of tools and of their properties must not vary.
        let a = serde_json::to_string(&tools()).unwrap();
        for _ in 0..5 {
            assert_eq!(serde_json::to_string(&tools()).unwrap(), a);
        }
        let names: Vec<_> = tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names.first().map(String::as_str), Some("apps"));
        assert_eq!(names.last().map(String::as_str), Some("batch"));
    }

    /// What every session pays for up front: the instructions and the
    /// always-loaded tools as tools/list sends them. Raise it on purpose
    /// only, with the reason in the commit.
    const ALWAYS_LOADED_BUDGET: usize = 19_500;

    #[test]
    fn the_always_loaded_context_stays_in_budget() {
        let list = tools();
        let tools_bytes: usize = list
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| ALWAYS_LOAD.contains(&t["name"].as_str().unwrap()))
            .map(|t| serde_json::to_string(t).unwrap().len())
            .sum();
        let total = INSTRUCTIONS.len() + tools_bytes;
        eprintln!(
            "always loaded: {total} bytes (instructions {}, tools {tools_bytes})",
            INSTRUCTIONS.len()
        );
        assert!(
            total <= ALWAYS_LOADED_BUDGET,
            "always-loaded context is {total} bytes, over the budget of {ALWAYS_LOADED_BUDGET}"
        );
    }
}
