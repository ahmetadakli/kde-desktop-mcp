//! The ids tree and find hand out (`[55]`): giving, checking and resolving them.

use std::collections::HashMap;

use crate::backend::{Backend, Cache, Info, R, WindowGeo};
use crate::render;
use crate::render::Line;
use crate::server::Server;
use crate::server::reads::{PREFETCH_MORE, search_fetch};

const MAX_REFS: usize = 20000;

/// Elements of a stale id's role and name offered at most, and matches of
/// its name looked through for them.
const STALE_SHOWN: usize = 3;

const STALE_SEARCHED: usize = 20;

pub(crate) struct Refs<Id> {
    pub(crate) map: HashMap<u64, Ref<Id>>,
    /// The id last issued for each element (and app), so reading the same
    /// element again prints the same number (see `Server::add_ref`).
    pub(crate) index: HashMap<(Id, String), u64>,
    pub(crate) next: u64,
}

/// An issued id: the element, its app, and its role and name at the time,
/// so a re-rendered page that dropped or reused the object is noticed.
#[derive(Clone)]
pub(crate) struct Ref<Id> {
    pub(crate) id: Id,
    pub(crate) app: String,
    pub(crate) role: String,
    pub(crate) name: String,
    /// Whether `name` must still match on resolve (see `name_is_stable`).
    check_name: bool,
}

/// Roles whose accessible name follows their content or a title that
/// changes while the element stays the same: window, dialog and tab titles,
/// documents (the page title), labels and status text, progress, and fields
/// or pickers some toolkits name after their value. Ids of these are
/// checked by role only.
const VOLATILE_NAME_ROLES: [&str; 31] = [
    // AT-SPI
    "frame",
    "window",
    "dialog",
    "alert",
    "page tab",
    "document web",
    "document frame",
    "document text",
    "document email",
    "document spreadsheet",
    "document presentation",
    "label",
    "static",
    "status bar",
    "progress bar",
    "level bar",
    "tool tip",
    "notification",
    "terminal",
    "text",
    "entry",
    "password text",
    "combo box",
    "spin button",
    "slider",
    // UI Automation
    "document",
    "tabitem",
    "statusbar",
    "progressbar",
    "combobox",
    "spinner",
];

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ ids

    /// Issue an id for `id`, remembering the role and name in `info`. An element
    /// read again (same backend object, same app) keeps its id while it
    /// still passes the identity check `resolve_with_app` makes; otherwise
    /// (renamed, other role) it gets a new one, and the old id stays stale.
    pub(crate) async fn add_ref(&self, id: &B::Id, info: &Info<B::Id>, app: &str) -> u64 {
        let mut guard = self.refs.lock().await;
        let refs = &mut *guard;
        let key = (id.clone(), app.to_string());
        let check_name = name_is_stable(info);
        if let Some(&rid) = refs.index.get(&key)
            && let Some(r) = refs.map.get_mut(&rid)
            && r.role == info.role
            && r.check_name == check_name
            && (!check_name || r.name == info.name)
        {
            // Unchecked names may change: keep the latest for messages.
            r.name.clone_from(&info.name);
            return rid;
        }
        if refs.map.len() > MAX_REFS {
            // Numbers keep counting up: a cleared id reads as unknown,
            // never as another element.
            refs.map.clear();
            refs.index.clear();
        }
        let rid = refs.next;
        refs.next += 1;
        let r = Ref {
            id: id.clone(),
            app: app.to_string(),
            role: info.role.clone(),
            name: info.name.clone(),
            check_name,
        };
        refs.map.insert(rid, r);
        refs.index.insert(key, rid);
        rid
    }

    /// The element and app behind an id, after checking the allowlist and
    /// that the element still has the role (and stable name) it was issued
    /// with. Every use of an id goes through here, reads included, so a
    /// stale id never acts on, or reads, another element.
    pub(crate) async fn resolve_with_app(&self, rid: i64) -> R<(B::Id, String)> {
        let r = self.resolve_ref(rid).await?;
        Ok((r.id, r.app))
    }

    /// `resolve_with_app`, with the role the element (still) has.
    pub(crate) async fn resolve_ref(&self, rid: i64) -> R<Ref<B::Id>> {
        let found = self.refs.lock().await.map.get(&(rid as u64)).cloned();
        let r = found.ok_or_else(|| format!("unknown id {rid}; call tree/find again"))?;
        if !self.is_allowed(&r.app) {
            return Err(self.not_allowed(&r.app));
        }
        // A name that could not be read is no change of name.
        let (role, name) = self.b.identity_checked(&r.id).await;
        let name = name.unwrap_or_else(|| r.name.clone());
        if role != r.role || (r.check_name && name != r.name) {
            let now = if role.is_empty() {
                "now gone or not answering".to_string()
            } else {
                format!("now {}", render::role_and_name(&role, &name))
            };
            let was = render::role_and_name(&r.role, &r.name);
            let same = self.same_role_and_name(&r).await;
            return Err(if same.is_empty() {
                format!("stale id {rid} (was {was}, {now}); call tree/find again")
            } else {
                format!(
                    "stale id {rid} (was {was}, {now}); not acted on. visible now with its \
                     role and name (pass one id):\n{same}"
                )
            });
        }
        Ok(r)
    }

    /// The lines (with fresh ids) of the visible elements of `r`'s app with
    /// its role and name, at most STALE_SHOWN; "" when there are none or
    /// the name is empty. Offered on a stale id (a page that re-rendered
    /// often gives the same button a new object), never acted on.
    async fn same_role_and_name(&self, r: &Ref<B::Id>) -> String {
        if r.name.trim().is_empty() {
            return String::new();
        }
        let Some(windows) = self.b.app_windows(&r.app).await else {
            return String::new();
        };
        let (hits, mut cache, _) = self
            .read_app(
                None,
                &windows,
                Cache::new(),
                search_fetch(render::FIND_TEXT_LIMIT, render::FIND_MAX_SEEN),
                search_fetch(render::FIND_TEXT_LIMIT, PREFETCH_MORE),
                |c| render::find(c, &windows, &r.name, &r.role, STALE_SEARCHED),
            )
            .await;
        let name = render::fold(&r.name);
        let same: Vec<B::Id> = hits
            .into_iter()
            .filter(|id| cache[id].role == r.role && render::fold(&cache[id].name) == name)
            .take(STALE_SHOWN)
            .collect();
        if same.is_empty() {
            return String::new();
        }
        self.b.fill_actions(&mut cache, &same).await;
        let lines = same
            .into_iter()
            .map(|id| Line::Node { depth: 0, id })
            .collect();
        self.print(lines, &cache, &r.app).await.0
    }

    /// The allowlist name of `w`'s app, found as the window list allows
    /// windows: the compositor's app id when the allowlist names it, else
    /// the accessibility name of its process, else the longest entry its
    /// app id contains (Hyprland's `org.kde.konsole` for `konsole` when the
    /// app is not in the accessibility tree).
    pub(crate) async fn window_app(&self, w: &WindowGeo) -> String {
        let policy = self.policy();
        if policy.tier(&w.app.to_lowercase()).is_some() {
            return w.app.clone();
        }
        let name = self.b.window_app(w).await;
        if policy.tier(&name.to_lowercase()).is_some() {
            return name;
        }
        let class = w.app.to_lowercase();
        policy
            .names()
            .into_iter()
            .filter(|n| class.contains(n.as_str()))
            .max_by_key(String::len)
            .unwrap_or(name)
    }
}

/// Whether an element's name identifies it well enough to compare on
/// resolve: it has one, it is not editable, and its role does not rename it.
pub(crate) fn name_is_stable<Id>(info: &Info<Id>) -> bool {
    !info.name.is_empty()
        && !info.states.contains(&"editable")
        && !VOLATILE_NAME_ROLES.contains(&info.role.as_str())
}
