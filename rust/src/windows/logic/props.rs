//! A UI Automation element's properties as roles, states and actions.

use super::text::preview;

/// uiautomation's ControlTypeName without "Control", lower-cased, indexed
/// by UIA_*ControlTypeId - 50000.
const CONTROL_TYPES: [&str; 41] = [
    "button",
    "calendar",
    "checkbox",
    "combobox",
    "edit",
    "hyperlink",
    "image",
    "listitem",
    "list",
    "menu",
    "menubar",
    "menuitem",
    "progressbar",
    "radiobutton",
    "scrollbar",
    "slider",
    "spinner",
    "statusbar",
    "tab",
    "tabitem",
    "text",
    "toolbar",
    "tooltip",
    "tree",
    "treeitem",
    "custom",
    "group",
    "thumb",
    "datagrid",
    "dataitem",
    "document",
    "splitbutton",
    "window",
    "pane",
    "header",
    "headeritem",
    "table",
    "titlebar",
    "separator",
    "semanticzoom",
    "appbar",
];

/// Role for a UIA control type id; None for ids uiautomation does not know.
pub fn role_name(control_type: i32) -> Option<&'static str> {
    usize::try_from(control_type - 50000)
        .ok()
        .and_then(|i| CONTROL_TYPES.get(i).copied())
}

pub const TOGGLE_ON: i32 = 1;

pub const EXPANDED: i32 = 1;

pub const PARTIALLY_EXPANDED: i32 = 2;

/// ExpandCollapseState_LeafNode: the pattern is there, but nothing opens.
pub const LEAF_NODE: i32 = 3;

/// UIA_MenuItemControlTypeId.
const MENU_ITEM: i32 = 50011;

/// Everything the Python backend reads about one element, as fetched in one
/// UIA cache request.
#[derive(Clone, Debug)]
pub struct Props {
    pub name: String,
    pub control_type: i32,
    pub offscreen: bool,
    pub focused: bool,
    pub enabled: bool,
    pub focusable: bool,
    pub hwnd: i32,
    pub pid: u32,
    pub invoke: bool,
    pub toggle: bool,
    pub expand: bool,
    pub select: bool,
    pub value: bool,
    pub text: bool,
    pub legacy: bool,
    pub toggle_state: i32,
    pub selected: bool,
    pub expand_state: i32,
    pub value_text: String,
    pub read_only: bool,
    pub default_action: String,
    /// UIA IsPassword: a password field, shown as role "password text".
    pub password: bool,
}

impl Default for Props {
    /// What Python's `_safe` defaults amount to for an unreadable element.
    fn default() -> Self {
        Props {
            name: String::new(),
            control_type: 0,
            offscreen: true,
            focused: false,
            enabled: true,
            focusable: false,
            hwnd: 0,
            pid: 0,
            invoke: false,
            toggle: false,
            expand: false,
            select: false,
            value: false,
            text: false,
            legacy: false,
            toggle_state: 0,
            selected: false,
            expand_state: 0,
            value_text: String::new(),
            read_only: true,
            default_action: String::new(),
            password: false,
        }
    }
}

impl Props {
    /// The control type's name; a password field (IsPassword) reads as
    /// AT-SPI's "password text", so its text is hidden like on Linux.
    pub fn role(&self) -> &'static str {
        match role_name(self.control_type) {
            Some("edit") if self.password => "password text",
            r => r.unwrap_or(""),
        }
    }

    fn is_text_role(&self) -> bool {
        matches!(self.role(), "edit" | "password text" | "document")
    }

    /// TextPattern must be read live for the preview (it is not cacheable).
    pub fn wants_document_text(&self) -> bool {
        !self.value && self.is_text_role() && self.text
    }

    /// Preview from the cached ValuePattern value; None when there is none.
    pub fn value_preview(&self, limit: usize) -> Option<String> {
        self.value.then(|| preview(&self.value_text, limit))
    }

    fn editable(&self) -> bool {
        if self.value {
            return !self.read_only;
        }
        // Rich edit controls (e.g. Windows 11 Notepad) expose TextPattern only.
        self.is_text_role() && self.focusable && self.enabled
    }

    /// Python `UiaNode.states()`; `foreground` is the foreground window handle.
    pub fn states(&self, foreground: i32) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.focused {
            out.push("focused");
        }
        if self.toggle && self.toggle_state == TOGGLE_ON {
            out.push("checked");
        }
        if self.select && self.selected {
            out.push("selected");
        }
        if self.expand && matches!(self.expand_state, EXPANDED | PARTIALLY_EXPANDED) {
            out.push("expanded");
        }
        if self.role() == "window" && self.hwnd != 0 && self.hwnd == foreground {
            out.push("active");
        }
        if self.editable() {
            out.push("editable");
        }
        if !self.enabled {
            out.push("disabled");
        }
        out
    }

    /// Python `_action_table` names, in order; but a menu entry that opens
    /// a submenu lists expand first, its default (as Qt's "Show Menu"):
    /// Invoke on a Win11 menu bar entry opens nothing. A leaf node has
    /// nothing to expand.
    pub fn actions(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        let expand = self.expand && self.expand_state != LEAF_NODE;
        let submenu = expand && self.control_type == MENU_ITEM;
        if submenu {
            out.push("expand");
            out.push("collapse");
        }
        if self.invoke {
            out.push("invoke");
        }
        if self.toggle {
            out.push("toggle");
        }
        if expand && !submenu {
            out.push("expand");
            out.push("collapse");
        }
        if self.select {
            out.push("select");
        }
        if !self.invoke && self.legacy && !self.default_action.is_empty() {
            out.push("default");
        }
        out
    }
}

/// A pixel click's hit that is only part of a control (the text or image
/// inside a button, an unnamed piece): its owner names the click better.
pub fn hit_is_part(role: &str, name: &str) -> bool {
    matches!(role, "text" | "image" | "custom" | "group" | "pane" | "") || name.trim().is_empty()
}

/// Controls a pixel click on one of their parts is named by.
pub fn hit_owner(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "splitbutton"
            | "hyperlink"
            | "checkbox"
            | "radiobutton"
            | "menuitem"
            | "listitem"
            | "treeitem"
            | "tabitem"
            | "combobox"
            | "dataitem"
            | "headeritem"
            | "edit"
    )
}

/// MSAA's STATE_SYSTEM_BUSY: a browser's document still loading.
pub const STATE_BUSY: u32 = 0x800;

/// The toolkit (`Backend::toolkit_of`) of an element from its UIA
/// FrameworkId and its top-level window's class: "chromium" for Chromium
/// browsers and Electron apps, "gecko" for Firefox, else "".
pub fn web_toolkit(framework: &str, root_class: &str) -> &'static str {
    if framework.eq_ignore_ascii_case("chrome") || root_class.starts_with("Chrome_WidgetWin") {
        "chromium"
    } else if framework.eq_ignore_ascii_case("gecko") || root_class == "MozillaWindowClass" {
        "gecko"
    } else {
        ""
    }
}
