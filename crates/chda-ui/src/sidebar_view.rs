//! The repository / worktree / session tree with git and agent badges.

use std::cell::Cell;

mod project_filter;
mod project_sections;
use project_sections::{DropTargets, SectionEditor};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::status_icon::status_icon;
use crate::ui_color::fit_color;
#[cfg(test)]
use crate::ui_color::{luminance, ratio};
use crate::workspace_view::blend;

use chda_core::{
    AgentStatus, CheckState, DiffSummary, GitBadges, Identicon, PaneId, PrInfo, PrState, RepoEntry,
    SessionEntry, SessionIdentity, SessionKey, SessionKind, SessionRow, Sidebar, TabId,
    WorktreeEntry, activity_age, relative_age, session_activity_age,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, EventEmitter, FocusHandle, Focusable, Hsla,
    MouseButton, MouseDownEvent, Pixels, Point, Render, Window, div, prelude::*, relative,
};

/// What the user asked for in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Focus a pane in this worktree, or open one.
    OpenWorktree(PathBuf),
    /// Show the context menu for a worktree at a window position.
    WorktreeMenu(PathBuf, Point<Pixels>),
    RepoMenu(PathBuf, Point<Pixels>),
    /// Ask for a branch name for a new worktree of this repo.
    NewWorktree(PathBuf),
    /// Resume agent sessions: one opens a tab, several open one tab with a
    /// pane each.
    ResumeSessions(Vec<SessionPick>),
    AddRepo,
    EditSection(Option<String>),
    SaveSection {
        id: Option<String>,
        name: String,
    },
    SectionMenu(Option<String>, Point<Pixels>),
    SectionCollapsed {
        id: Option<String>,
        collapsed: bool,
    },
    MoveSection {
        from: String,
        to: String,
    },
    AssignRepoSection {
        repo: PathBuf,
        section: Option<String>,
    },
    AddReposToSection(Vec<PathBuf>, Option<String>),
    /// Enlarge a conversation's identicon in a popover at a window position.
    ShowIdenticon(SessionIdentity, Point<Pixels>),
    /// Restore typing focus after a repository disclosure changes.
    RefocusTerminal,
    /// Repositories were collapsed or expanded: save the state and restore
    /// typing focus.
    ReposCollapsed,
    /// Folders dropped outside a section use the default destination.
    AddRepos(Vec<PathBuf>),
    /// Open a URL (a pull request badge was clicked).
    OpenUrl(String),
    /// A Sessions row for a tab was clicked.
    FocusTab(TabId),
    /// A Sessions row for an agent pane was clicked: focus that exact pane,
    /// leaving its terminal's scroll position alone.
    FocusPane(PaneId),
    ClosePane(PaneId),
    CloseTab(TabId),
    /// Right-click on a parent's child summary: list its children.
    ChildMenu(Vec<chda_core::agents::ChildActivity>, Point<Pixels>),
    /// Right-click on a Sessions row: its pane's menu.
    SessionMenu(SessionKey, Point<Pixels>),
    /// Switch Sessions labels between branch aliases and branch names.
    ToggleActiveLabel,
    /// Switch Sessions sorting between Custom, Alphabetical, and Creation.
    ToggleSessionSort,
    ToggleSessions,
    ToggleProject,
    /// Switch project sorting between Alphabetical and Custom.
    ToggleProjectSort,
    /// Toggle bringing projects with open sessions to the top.
    ToggleProjectSessionsFirst,
    /// Unarchive a repository/folder back to the Projects list.
    UnarchiveRepo(PathBuf),
    /// Toggle collapsing the Archived projects section.
    ToggleArchived,
    /// The status dot of a worktree was clicked: go to its agent's pane.
    JumpToAgent(PathBuf),
    /// Open a read-only tab with the worktree's diff against its base.
    OpenDiff(PathBuf),
    /// A repository header was dropped on another repository: show `from`
    /// where `to` is.
    MoveRepo {
        from: PathBuf,
        to: PathBuf,
    },
}

/// A repository header being dragged to a new place in the list.
#[derive(Clone)]
pub(crate) struct RepoDrag {
    path: PathBuf,
    index: usize,
}

/// What follows the mouse while a repository header is dragged.
struct RepoDragPreview {
    name: String,
    fg: Hsla,
    bg: Hsla,
}

impl Render for RepoDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(self.bg)
            .border_1()
            .border_color(self.fg.opacity(0.3))
            .text_sm()
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(self.fg)
            .shadow_md()
            .child(self.name.clone())
    }
}

/// Distance from PROJECT's top or bottom edge that scrolls while dragging.
const DRAG_SCROLL_EDGE: f32 = 32.0;
const REPO_CONTEXT_HEIGHT: f32 = 32.0;

/// A past agent session to resume, and the worktree it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPick {
    pub worktree: PathBuf,
    pub agent: String,
    pub session: String,
}

/// How an agent is labeled in session lists.
#[derive(Clone, Debug)]
pub struct AgentLabel {
    /// Agent id, e.g. `claude`.
    pub id: String,
    /// e.g. `CC`.
    pub short: String,
    /// e.g. `Claude Code`.
    pub name: String,
    pub color: Hsla,
}

/// Provider-confirmed children of one parent agent, shown under the
/// parent's Sessions row (its pane's row, else its tab's first row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChildGroup {
    pub pane: PaneId,
    pub tab: TabId,
    pub agent: String,
    pub session: String,
    pub label: String,
    pub children: Vec<chda_core::agents::ChildActivity>,
}

/// Label colors, by adapter order.
const AGENT_COLORS: [u32; 6] = [0xcba6f7, 0x94e2d5, 0xf9e2af, 0xf5c2e7, 0x74c7ec, 0xfab387];

impl AgentLabel {
    pub fn new(index: usize, id: &str, short: String, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            short,
            name: name.to_owned(),
            color: gpui::rgb(AGENT_COLORS[index % AGENT_COLORS.len()]).into(),
        }
    }
}

use crate::ui_icon::{Icon, icon as vector_icon};

/// A session's usage for its tooltip: the token breakdown, the cost at API
/// list prices, and the plan limit when the agent reports one. Empty when
/// the transcript records no usage.
fn usage_lines(usage: &chda_core::agents::Usage) -> String {
    use chda_core::agents::compact_tokens as k;
    if usage.is_empty() {
        return String::new();
    }
    let s = usage.summed();
    let mut parts = vec![format!("{} in", k(s.input))];
    let writes = s.cache_write_5m + s.cache_write_1h;
    if writes > 0 {
        parts.push(format!("{} cache write", k(writes)));
    }
    if s.cache_read > 0 {
        parts.push(format!("{} cache read", k(s.cache_read)));
    }
    parts.push(format!("{} out", k(s.output)));
    let mut text = format!("\n{} tokens: {}", k(usage.total()), parts.join(", "));
    let models: Vec<&str> = usage.models.iter().map(|m| m.model.as_str()).collect();
    let (dollars, complete) = usage.cost();
    if dollars > 0.0 {
        let approx = if complete {
            "\u{2248}"
        } else {
            "at least \u{2248}"
        };
        text.push_str(&format!(
            "\n{approx} ${dollars:.2} at API list prices ({}). Subscriptions are not billed per token.",
            models.join(", ")
        ));
    }
    if let Some(limit) = usage.limit {
        let window = match limit.window_minutes {
            10_080 => "weekly".to_owned(),
            m if m % 1_440 == 0 => format!("{}-day", m / 1_440),
            m if m % 60 == 0 => format!("{}-hour", m / 60),
            m => format!("{m}-minute"),
        };
        text.push_str(&format!(
            "\nPlan limit: {}% of the {window} window used at the last turn.",
            limit.used_percent
        ));
    }
    text
}

/// Tooltip for an operation running on a worktree, e.g. "deleting".
fn busy_tooltip(busy: &str) -> String {
    let mut chars = busy.chars();
    let first = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    format!("{first}{} this worktree\u{2026}", chars.as_str())
}

/// The active tab and its focused pane, if it has panes.
pub(crate) type Focus = (TabId, Option<PaneId>);

pub struct SidebarView {
    pub model: Sidebar,
    pub(crate) project_sections: Vec<chda_config::ProjectSection>,
    repo_sections: std::collections::BTreeMap<PathBuf, String>,
    uncategorized_collapsed: bool,
    section_editor: Option<SectionEditor>,
    filter: project_filter::ProjectFilter,
    pub(crate) filter_input: gpui::Entity<crate::text_input::TextInput>,
    section_drop_targets: DropTargets,
    pub(crate) child_groups: Vec<ChildGroup>,
    pub active_label: chda_config::ActiveLabel,
    pub(crate) sessions_collapsed: bool,
    pub session_sort: chda_config::SessionSortMode,
    pub(crate) project_collapsed: bool,
    pub project_sort: chda_config::ProjectSortMode,
    pub project_sessions_first: bool,
    pub(crate) archived_repos: Vec<PathBuf>,
    pub(crate) archived_collapsed: bool,
    /// Set of repository paths that currently have at least one open session
    /// (including sessions in worktrees and other open windows).
    pub open_session_repos: std::collections::HashSet<PathBuf>,
    /// When true (e.g. context menu is open), defer reordering so items don't slip.
    pub context_menu_open: bool,
    /// Frozen open-session repos while context menu or drag is active.
    pub(crate) frozen_session_repos: Option<std::collections::HashSet<PathBuf>>,
    /// The width the window gives the sidebar, as of its last render; `None`
    /// until the window has said.
    width: Option<f32>,
    sticky_repo: Option<PathBuf>,
    /// How far the sticky repository's group starts above PROJECT's top, as
    /// of the last layout; collapsing it from the sticky name scrolls back
    /// by this much.
    sticky_overhang: Rc<Cell<Pixels>>,
    /// The first session index has finished.
    pub sessions_loaded: bool,
    /// Labels and names of the agents chda knows.
    pub agents: Vec<AgentLabel>,
    /// Sessions cmd-clicked to resume together, in click order.
    pub picked: Vec<SessionPick>,
    expanded: Vec<PathBuf>,
    /// Highlighted PROJECT worktree: the focused pane's, or a notification's
    /// whose pane is gone.
    pub(crate) selected: Option<PathBuf>,
    selection_from_row: bool,
    /// The active tab and its focused pane; Sessions highlights their row.
    pub(crate) focus: Option<Focus>,
    /// Sessions scrolls only when the user scrolls it.
    pub(crate) sessions_scroll: gpui::ScrollHandle,
    /// PROJECT, which navigation reveals worktrees in.
    pub(crate) project_scroll: gpui::ScrollHandle,
    /// The PROJECT row to bring into view once it is laid out; always the
    /// highlighted one.
    reveal: Option<PathBuf>,
    /// A navigation target whose worktree is not listed yet, such as a
    /// worktree just created.
    pending_reveal: Option<PathBuf>,
    /// The focused pane's directory at the last sync.
    focus_cwd: Option<PathBuf>,
    /// The focus when a notification's worktree took the highlight; it keeps
    /// it until the focus moves.
    held: Option<(Option<Focus>, Option<PathBuf>)>,
    focus_handle: FocusHandle,
    fg: Hsla,
    bg: Hsla,
    /// Folders dragged over the window from another app.
    dragged: crate::external_drop::Dragged,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

/// Highlight of a selected row: the foreground at this opacity.
const SELECTED_ROW: f32 = 0.14;

/// Background of a row whose agent waits for input.
fn waiting_tint(fg: Hsla, bg: Hsla) -> Hsla {
    status_color(Some(AgentStatus::WaitingInput), fg, bg).opacity(0.16)
}

/// The hue of `status`, or gray without a live agent, before it is fitted
/// to a theme.
fn status_base(status: Option<AgentStatus>) -> Hsla {
    gpui::rgb(match status {
        None => 0x6c7086,
        Some(AgentStatus::Idle) => 0xf9e2af,
        Some(AgentStatus::Working) => 0x89b4fa,
        Some(AgentStatus::WaitingInput) => 0xfab387,
        Some(AgentStatus::Review) => 0xa6e3a1,
    })
    .into()
}

/// The icon color of `status`, or gray without a live agent, on `bg` in a
/// theme whose text is `fg`. A hue that stands out less than 3:1 from `bg`
/// or from a row selected on it (WCAG 2.2 SC 1.4.11 for state graphics)
/// darkens on a light background and lightens on a dark one until it does.
pub fn status_color(status: Option<AgentStatus>, fg: Hsla, bg: Hsla) -> Hsla {
    fit_color(status_base(status), &[bg, blend(bg, fg, SELECTED_ROW)], 3.0)
}

/// Fit a sidebar mark to normal, selected and waiting rows.
fn sidebar_mark_color(base: Hsla, fg: Hsla, bg: Hsla, minimum: f32) -> Hsla {
    let waiting = waiting_tint(fg, bg);
    fit_color(
        base,
        &[
            bg,
            blend(bg, fg, SELECTED_ROW),
            blend(bg, waiting.opacity(1.0), waiting.a),
            blend(bg, fg, 0.08),
        ],
        minimum,
    )
}

/// Side of one identicon cell in a Sessions row: five of them are 15px,
/// which fits the row's text line, so the row stays as tall as without it.
pub(crate) const ROW_IDENTICON_CELL: f32 = 3.0;

/// The room a row's picture takes: its width and the gap after it.
const ROW_IDENTICON_SLOT: f32 = 5.0 * ROW_IDENTICON_CELL + 4.0;

/// Pictures are left out of Sessions rows narrower than this, where a name
/// would fall under the width the narrow-sidebar scenarios keep readable. The
/// sidebar's minimum width is under it, so the narrowest layout is unchanged.
const SESSION_PICTURE_MIN_WIDTH: f32 = 200.0;

/// How narrow a Sessions label may get before the rest of the row yields. A
/// row with a picture gives the picture's room back from this reserve, so
/// the narrowest sidebar still fits the pane number, age and close control
/// and the label truncates instead.
const SESSION_LABEL_MIN: f32 = 48.0;

/// The identicon's cells as colored squares on a faint tile.
pub(crate) fn identicon_element(
    icon: &Identicon,
    cell: Pixels,
    color: Hsla,
    tile: Hsla,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(tile)
        .children(icon.cells.iter().map(|row| {
            div().flex().children(
                row.iter()
                    .map(|on| div().size(cell).when(*on, |d| d.bg(color))),
            )
        }))
}

/// The identicon's color: its hue, kept readable on the surfaces a Sessions
/// row can have (plain, selected, waiting, hovered) like the status marks.
pub(crate) fn identicon_color(icon: &Identicon, fg: Hsla, bg: Hsla) -> Hsla {
    let base = gpui::hsla(f32::from(icon.hue) / 360.0, 0.6, 0.55, 1.0);
    sidebar_mark_color(base, fg, bg, 3.0)
}

fn pr_badge(pr: &PrInfo, bg: Hsla) -> (&'static str, Hsla) {
    // Primer fgColor.open / done / closed, with the default light/dark modes.
    let light = bg.l > 0.5;
    let (icon, color) = match pr.state {
        PrState::Open => ("\u{25cf}", if light { 0x1a7f37 } else { 0x3fb950 }),
        PrState::Merged => ("\u{2713}", if light { 0x8250df } else { 0xab7df8 }),
        PrState::Closed => ("\u{2715}", if light { 0xd1242f } else { 0xf85149 }),
    };
    (icon, gpui::rgb(color).into())
}

/// Child agents of one parent by state. Waiting and unknown children have
/// their own counts, so the summary never hides a child that needs the user
/// and never claims that nothing runs when the provider cannot tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChildCounts {
    pub working: usize,
    pub waiting: usize,
    pub unknown: usize,
    pub total: usize,
}

impl ChildCounts {
    pub(crate) fn of(children: &[chda_core::agents::ChildActivity]) -> Self {
        use chda_core::agents::ChildState;
        let count = |state| children.iter().filter(|e| e.child.state == state).count();
        Self {
            working: count(ChildState::Working),
            waiting: count(ChildState::WaitingInput),
            unknown: count(ChildState::Unknown),
            total: children.len(),
        }
    }

    /// The most urgent active child state for the concentric status ring, if any.
    pub(crate) fn ring_status(&self) -> Option<AgentStatus> {
        if self.waiting > 0 {
            Some(AgentStatus::WaitingInput)
        } else if self.working > 0 {
            Some(AgentStatus::Working)
        } else {
            None
        }
    }

    /// Summary of active (working or waiting) children for tab and worktree tooltips.
    pub(crate) fn describe_active(&self, agent: &str) -> Option<String> {
        let mut parts = Vec::new();
        if self.waiting > 0 {
            parts.push(match self.waiting {
                1 => "1 child waiting for input".to_owned(),
                n => format!("{n} children waiting for input"),
            });
        }
        if self.working > 0 {
            parts.push(match self.working {
                1 => "1 child working".to_owned(),
                n => format!("{n} children working"),
            });
        }
        (!parts.is_empty()).then(|| format!("{agent}: {}.", parts.join(", ")))
    }

    /// Show the working count, even zero, unless waiting or unknown
    /// children make a zero misleading.
    fn show_working(&self) -> bool {
        self.working > 0 || (self.waiting == 0 && self.unknown == 0)
    }

    /// The summary in words, for the hover hint.
    pub(crate) fn describe(&self, agent: &str) -> String {
        let mut parts = Vec::new();
        if self.show_working() {
            parts.push(format!("{} working", self.working));
        }
        if self.waiting > 0 {
            parts.push(format!("{} waiting for input", self.waiting));
        }
        if self.unknown > 0 {
            parts.push(format!("{} unknown", self.unknown));
        }
        let children = match self.total {
            1 => "1 child".to_owned(),
            n => format!("{n} children"),
        };
        parts.push(children);
        format!("{agent}: {}. Right-click for details.", parts.join(", "))
    }
}

pub(crate) fn child_ring_status(groups: &[&ChildGroup]) -> Option<AgentStatus> {
    let mut has_working = false;
    for group in groups {
        match ChildCounts::of(&group.children).ring_status() {
            Some(AgentStatus::WaitingInput) => return Some(AgentStatus::WaitingInput),
            Some(AgentStatus::Working) => has_working = true,
            _ => {}
        }
    }
    has_working.then_some(AgentStatus::Working)
}

/// Below this Sessions width a child summary keeps one icon.
const NARROW_SESSIONS: f32 = 240.0;

impl SidebarView {
    /// `color` deepened or lightened within its hue to stand out 3:1 on the
    /// sidebar and on selected rows, as status icons do, in any theme.
    fn readable(&self, color: Hsla) -> Hsla {
        fit_color(
            color,
            &[self.bg, blend(self.bg, self.fg, SELECTED_ROW)],
            3.0,
        )
    }

    /// Sessions is too narrow for child counts beside the label, pane
    /// number and age; measured from the last frame.
    fn narrow_sessions(&self) -> bool {
        let width = f32::from(self.sessions_scroll.bounds().size.width);
        width > 0.0 && width < NARROW_SESSIONS
    }

    /// Sessions is wide enough for rows to carry their pictures.
    fn pictures_fit(&self) -> bool {
        self.width
            .is_none_or(|width| width >= SESSION_PICTURE_MIN_WIDTH)
    }

    /// The window gives the sidebar this width. Taken from the window rather
    /// than measured, so a narrowed sidebar never draws a frame with pictures.
    pub(crate) fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != Some(width) {
            self.width = Some(width);
            cx.notify();
        }
    }

    /// One parent's children on its Sessions row: a count per state with an
    /// icon, the waiting count in the waiting color. A narrow sidebar keeps
    /// one icon for the most urgent state, so the label, pane number and age
    /// keep their room. Hover names the agent and counts; right-click lists
    /// every child.
    fn render_child_summary(&self, group: &ChildGroup, cx: &mut Context<Self>) -> AnyElement {
        let fg = self.fg;
        let narrow = self.narrow_sessions();
        let agent_color = self
            .agents
            .iter()
            .find(|a| a.id == group.agent)
            .map_or(fg.opacity(0.7), |a| self.readable(a.color));
        let pane = group.pane.raw();
        let counts = ChildCounts::of(&group.children);
        let name = self.agent_display_name(&group.agent);
        let count = |icon: Icon, n: usize, color: Hsla| {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_0p5()
                .text_color(color)
                .child(vector_icon(icon, color))
                .child(n.to_string())
        };
        let waiting = status_color(Some(AgentStatus::WaitingInput), self.fg, self.bg);
        let children = group.children.clone();
        div()
            .id(ElementId::Name(format!("children-{pane}").into()))
            .debug_selector(move || format!("children-{pane}"))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_xs()
            .tooltip(crate::tooltip::text(counts.describe(&name)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(SidebarEvent::ChildMenu(children.clone(), e.position));
                }),
            )
            .when(narrow, |d| {
                // It stands in for the agent's badge, in the agent's color
                // unless a child waits.
                let (icon, color) = if counts.waiting > 0 {
                    (Icon::ChildWaiting, waiting)
                } else if counts.working > 0 {
                    (Icon::ChildWorking, agent_color)
                } else if counts.unknown > 0 {
                    (Icon::ChildUnknown, agent_color)
                } else {
                    (Icon::Children, agent_color)
                };
                d.flex_shrink_0().child(vector_icon(icon, color))
            })
            .when(!narrow && counts.waiting > 0, |d| {
                d.child(count(Icon::ChildWaiting, counts.waiting, waiting))
            })
            .when(!narrow && counts.show_working(), |d| {
                d.child(count(Icon::ChildWorking, counts.working, fg.opacity(0.7)))
            })
            .when(!narrow && counts.unknown > 0, |d| {
                d.child(count(Icon::ChildUnknown, counts.unknown, fg.opacity(0.7)))
            })
            .when(!narrow, |d| {
                d.child(count(Icon::Children, counts.total, fg.opacity(0.5)))
            })
            .into_any_element()
    }

    /// A section header: a toggle with the chevron, `name` and `count` that
    /// collapses or expands the section, and `button` beside it. The button
    /// stays outside the toggle so hovering it shows only its own tooltip.
    fn section_header(
        &self,
        name: &'static str,
        collapsed: bool,
        count: usize,
        toggle: SidebarEvent,
        button: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let fg = self.fg;
        // Keep the count and the project actions on separate lines when
        // they would crowd out the title or overlap each other.
        let stacked = name == "Projects"
            && self
                .width
                .is_some_and(|w| w < if self.filter.active() { 320.0 } else { 270.0 });
        let selector = format!(
            "{}-section-toggle",
            if name == "Projects" {
                "project".into()
            } else {
                name.to_lowercase()
            }
        );
        div()
            .flex_none()
            .flex()
            .flex_row()
            .when(stacked, |d| d.flex_col())
            .text_xs()
            .text_color(fg.opacity(0.6))
            .hover(|s| s.bg(fg.opacity(0.08)))
            .child(
                div()
                    .id(ElementId::Name(selector.clone().into()))
                    .debug_selector(move || selector)
                    .when(!stacked, |d| d.flex_1())
                    .when(stacked, |d| d.flex_none().pr_2())
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl_2()
                    .pt_2()
                    .pb_1()
                    .cursor_pointer()
                    .tooltip(crate::tooltip::text(if collapsed {
                        format!("Expand {name}")
                    } else {
                        format!("Collapse {name}")
                    }))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(toggle.clone())))
                    .child(div().w_3().child(if collapsed { "▸" } else { "▾" }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("{}-count", name.to_lowercase()).into(),
                            ))
                            .debug_selector(move || format!("{}-count", name.to_lowercase()))
                            .flex_none()
                            .rounded_sm()
                            .px_1()
                            .ml_1()
                            .bg(fg.opacity(0.1))
                            .tooltip(crate::tooltip::text(format!(
                                "{count} {}",
                                name.to_lowercase()
                            )))
                            .child(if name == "Projects" && self.filter.active() {
                                format!("{} / {count}", self.matched_projects())
                            } else {
                                count.to_string()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .pr_2()
                    .when(!stacked, |d| d.pt_2())
                    .when(stacked, |d| d.justify_end())
                    .pb_1()
                    .child(button),
            )
    }

    pub fn new(fg: Hsla, bg: Hsla, agents: Vec<AgentLabel>, cx: &mut Context<Self>) -> Self {
        Self {
            model: Sidebar::new(),
            project_sections: Vec::new(),
            repo_sections: Default::default(),
            uncategorized_collapsed: false,
            section_editor: None,
            filter: Default::default(),
            filter_input: Self::new_filter(fg, bg, cx),
            section_drop_targets: Default::default(),
            child_groups: Vec::new(),
            active_label: Default::default(),
            sessions_collapsed: false,
            session_sort: chda_config::SessionSortMode::Custom,
            project_collapsed: false,
            project_sort: chda_config::ProjectSortMode::Custom,
            project_sessions_first: false,
            archived_repos: Vec::new(),
            archived_collapsed: true,
            open_session_repos: std::collections::HashSet::new(),
            context_menu_open: false,
            frozen_session_repos: None,
            width: None,
            sticky_repo: None,
            sticky_overhang: Rc::default(),
            sessions_loaded: false,
            agents,
            picked: Vec::new(),
            expanded: Vec::new(),
            selected: None,
            selection_from_row: false,
            focus: None,
            sessions_scroll: gpui::ScrollHandle::new(),
            project_scroll: gpui::ScrollHandle::new(),
            reveal: None,
            pending_reveal: None,
            focus_cwd: None,
            held: None,
            focus_handle: cx.focus_handle(),
            fg,
            bg,
            dragged: Default::default(),
        }
    }

    pub(crate) fn active_open_session_repos(&self) -> &std::collections::HashSet<PathBuf> {
        if let Some(frozen) = &self.frozen_session_repos {
            frozen
        } else {
            &self.open_session_repos
        }
    }

    pub(crate) fn sync_interaction_safety(&mut self, is_dragging: bool) {
        let interacting = self.context_menu_open || is_dragging;
        if interacting {
            if self.frozen_session_repos.is_none() {
                self.frozen_session_repos = Some(self.open_session_repos.clone());
            }
        } else {
            self.frozen_session_repos = None;
        }
    }

    /// Highlight a worktree and reveal it in PROJECT, e.g. for a
    /// notification whose pane is gone.
    pub fn select(&mut self, worktree: &std::path::Path, cx: &mut Context<Self>) {
        let held = (self.focus, self.focus_cwd.clone());
        self.select_context(self.focus, Some(worktree), true, cx);
        self.focus_cwd = held.1.clone();
        self.held = Some(held);
    }

    /// Follow the focus: Sessions highlights the focused row and PROJECT the
    /// worktree containing `cwd`. Only `navigation` (a focus change the user
    /// made) reveals that worktree, inside PROJECT; Sessions never scrolls.
    pub(crate) fn select_context(
        &mut self,
        focus: Option<Focus>,
        cwd: Option<&std::path::Path>,
        navigation: bool,
        cx: &mut Context<Self>,
    ) {
        let held = !navigation
            && self.held.as_ref().is_some_and(|(f, c)| {
                *f == focus && (self.selection_from_row || c.as_deref() == cwd)
            });
        self.focus = focus;
        self.focus_cwd = cwd.map(std::path::Path::to_path_buf);
        if held {
            cx.notify();
            return;
        }
        self.held = None;
        self.selection_from_row = false;
        if navigation {
            self.pending_reveal = cwd.map(std::path::Path::to_path_buf);
        } else if self.pending_reveal.as_deref() != cwd {
            // The focus moved on before the target was listed.
            self.pending_reveal = None;
        }
        let found = cwd
            .and_then(|cwd| self.model.worktree_for_path(cwd))
            .map(|(r, w)| (r.path.clone(), w.path.clone()));
        self.selected = found.as_ref().map(|(_, path)| path.clone());
        // A reveal not drawn yet (PROJECT collapsed, sidebar hidden) is for
        // the highlight it was scheduled with; once that moves on, expanding
        // PROJECT later must not scroll to the earlier worktree.
        if self.filter.cursor.is_none() && self.reveal.is_some() && self.reveal != self.selected {
            self.reveal = None;
        }
        if let Some((repo, path)) = found
            && self.pending_reveal.take().is_some()
        {
            if let Some(r) = self.model.repo_mut(&repo) {
                r.collapsed = false;
            }
            self.reveal_project_section(&repo, cx);
            self.reveal = Some(path);
        }
        cx.notify();
    }

    /// Select a branch row without navigating or changing terminal focus.
    fn select_row(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.selected = path;
        self.selection_from_row = true;
        self.held = Some((self.focus, self.focus_cwd.clone()));
        self.pending_reveal = None;
        self.reveal = None;
        cx.notify();
    }

    /// Highlight a folder the user just added and bring its row into view,
    /// opening its group when collapsed, without moving the terminal focus.
    /// Its worktrees may not be listed yet: the highlight and the reveal wait
    /// for the row to be drawn, and a later refresh keeps the selection.
    pub(crate) fn select_added(&mut self, path: &Path, cx: &mut Context<Self>) {
        let reopened = self
            .model
            .repo_mut(path)
            .is_some_and(|r| std::mem::take(&mut r.collapsed));
        self.reveal_project_section(path, cx);
        self.select_row(Some(path.to_path_buf()), cx);
        self.reveal = Some(path.to_path_buf());
        if reopened {
            cx.emit(SidebarEvent::ReposCollapsed);
        }
    }

    /// The Sessions row holding the focus.
    pub(crate) fn focused_session(&self) -> Option<SessionKey> {
        let (tab, pane) = self.focus?;
        chda_core::focused_session(&self.model.sessions, tab, pane)
    }

    /// New colors after a config reload.
    pub fn set_colors(&mut self, fg: Hsla, bg: Hsla, cx: &mut Context<Self>) {
        self.fg = fg;
        self.bg = bg;
        self.filter_input.update(cx, |input, cx| {
            input.fg = fg;
            input.bg = bg;
            cx.notify();
        });
        cx.notify();
    }

    /// Scroll PROJECT when a dragged repository header nears its top or
    /// bottom edge, so a target outside the visible part can be reached.
    /// Sessions never scrolls for a drag.
    fn scroll_while_dragging(&mut self, e: &gpui::DragMoveEvent<RepoDrag>, cx: &mut Context<Self>) {
        self.scroll_project_drag(e.event.position, e.bounds, cx);
    }

    fn scroll_project_drag(
        &mut self,
        position: Point<Pixels>,
        bounds: gpui::Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if position.x < bounds.left() || position.x > bounds.right() {
            return;
        }
        let edge = gpui::px(DRAG_SCROLL_EDGE);
        let step = if position.y < bounds.top() + edge {
            gpui::px(12.0)
        } else if position.y > bounds.bottom() - edge {
            gpui::px(-12.0)
        } else {
            return;
        };
        let scroll = &self.project_scroll;
        let mut offset = scroll.offset();
        let max = scroll.max_offset().y;
        offset.y = (offset.y + step).clamp(-max, gpui::px(0.0));
        if offset != scroll.offset() {
            scroll.set_offset(offset);
            cx.notify();
        }
    }

    /// Collapse or expand a repository's worktrees, from its header or the
    /// sticky name standing in for it.
    fn toggle_repo(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.filter.active() {
            return;
        }
        if let Some(r) = self.model.repo_mut(path) {
            r.collapsed = !r.collapsed;
        }
        cx.emit(SidebarEvent::ReposCollapsed);
        cx.notify();
    }

    /// Collapse or expand every repository's worktrees at once. A pending
    /// navigation does not expand one again afterwards.
    pub(crate) fn set_all_repos_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        for repo in &mut self.model.repos {
            repo.collapsed = collapsed;
        }
        self.reveal = None;
        self.pending_reveal = None;
        cx.emit(SidebarEvent::ReposCollapsed);
        cx.notify();
    }

    /// Whether the PROJECT bulk action collapses: some repository is open.
    pub(crate) fn any_repo_expanded(&self) -> bool {
        self.model.repos.iter().any(|r| !r.collapsed)
    }

    /// Repositories whose worktree lists are collapsed, to save.
    pub(crate) fn collapsed_repos(&self) -> Vec<PathBuf> {
        self.model
            .repos
            .iter()
            .filter(|r| r.collapsed)
            .map(|r| r.path.clone())
            .collect()
    }

    /// Show or hide a worktree's past sessions.
    pub(crate) fn toggle_expanded(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        if let Some(i) = self.expanded.iter().position(|p| p == path) {
            self.expanded.remove(i);
        } else {
            self.expanded.push(path.clone());
        }
        cx.notify();
    }

    fn render_repo(&self, index: usize, repo: &RepoEntry, cx: &mut Context<Self>) -> AnyElement {
        let fg = self.fg;
        let path = repo.path.clone();
        let collapsed = repo.collapsed && !self.filter.active();
        let drag = RepoDrag {
            path: path.clone(),
            index,
        };
        let header = div()
            .id(ElementId::Name(
                format!("repo:{}", repo.path.display()).into(),
            ))
            .debug_selector(move || format!("repo-{index}"))
            .when(!self.filter.active(), |d| d.on_drag(drag, {
                let (name, fg, bg) = (repo.name.clone(), fg, self.bg);
                move |_, _, _, cx| {
                    crate::external_drop::start_internal(cx);
                    cx.new(|_| RepoDragPreview {
                        name: name.clone(),
                        fg,
                        bg: blend(bg, fg, 0.12),
                    })
                }
            }))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.08)))
            .on_click({
                let path = path.clone();
                cx.listener(move |this, _, _, cx| this.toggle_repo(&path, cx))
            })
            .on_mouse_down(MouseButton::Right, repo_menu(path.clone(), cx))
            .child(div().w_3().text_color(fg.opacity(0.6)).child(if collapsed {
                "\u{25b8}"
            } else {
                "\u{25be}"
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(repo.name.clone()),
            )
            .when(self.filter.active(),|d|d.child(div().flex_1().min_w_0().text_xs().overflow_hidden()
                .text_ellipsis().whitespace_nowrap().text_color(fg.opacity(0.75))
                .child(repo.path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned()))
                .tooltip(crate::tooltip::text(repo.path.display().to_string())))
            .when_some(repo.members.as_ref(), |d, members| {
                let names: Vec<String> = members
                    .iter()
                    .map(|m| m.file_name().unwrap_or_default().to_string_lossy().into_owned())
                    .collect();
                d.child(
                    div()
                        .id(ElementId::Name(
                            format!("repo-members:{}", repo.path.display()).into(),
                        ))
                        .debug_selector(move || format!("repo-members-{index}"))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(fg.opacity(0.55))
                        .tooltip(crate::tooltip::text(format!(
                            "Multi-repo project: each worktree is one folder with the same branch in {}.",
                            names.join(", ")
                        )))
                        .child(plural(members.len(), "repo", "repos")),
                )
            })
            .when(!repo.folder, |d| {
                d.child(
                    div()
                        .id(ElementId::Name(
                            format!("repo-add:{}", repo.path.display()).into(),
                        ))
                        .px_1()
                        .rounded_sm()
                        .text_color(fg.opacity(0.7))
                        .hover(|s| s.bg(fg.opacity(0.15)))
                        .on_click({
                            let path = path.clone();
                            cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(SidebarEvent::NewWorktree(path.clone()));
                            })
                        })
                        .child("+"),
                )
            });
        // Dropping a header on this group moves that repository here; the
        // line shows which side it lands on.
        let marker = status_color(Some(AgentStatus::Working), self.fg, self.bg);
        let mut col = div()
            .flex()
            .flex_col()
            .drag_over::<RepoDrag>(move |style, drag, _, _| match drag.index.cmp(&index) {
                std::cmp::Ordering::Greater => style.border_t_2().border_color(marker),
                std::cmp::Ordering::Less => style.border_b_2().border_color(marker),
                std::cmp::Ordering::Equal => style,
            })
            .on_drop(cx.listener({
                let path = path.clone();
                move |this, drag: &RepoDrag, _, cx| {
                    if !this.filter.active() && drag.path != path {
                        cx.emit(SidebarEvent::MoveRepo {
                            from: drag.path.clone(),
                            to: path.clone(),
                        });
                    }
                }
            }))
            .child(header);
        if let Some(err) = &repo.error {
            col = col.child(
                div()
                    .px_4()
                    .text_xs()
                    .text_color(gpui::rgb(0xf38ba8))
                    .child(err.clone()),
            );
        }
        if let Some(hint) = &repo.pr_hint {
            col = col.child(
                div()
                    .px_4()
                    .text_xs()
                    .text_color(fg.opacity(0.5))
                    .child(hint.clone()),
            );
        }
        if !collapsed {
            for wt in self.filter.rows(repo) {
                col = col.child(self.render_worktree(wt, repo, cx));
            }
        }
        col.into_any_element()
    }

    fn render_archived_repo(
        &self,
        index: usize,
        repo: &RepoEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = self.fg;
        let path = repo.path.clone();
        let unarchive_sel = format!("unarchive:{}", repo.path.display());
        let unarchive_btn = div()
            .id(ElementId::Name(
                format!("unarchive:{}", repo.path.display()).into(),
            ))
            .debug_selector(move || unarchive_sel.clone())
            .px_1()
            .rounded_sm()
            .text_xs()
            .text_color(fg.opacity(0.7))
            .hover(|s| s.bg(fg.opacity(0.15)).text_color(fg))
            .tooltip(crate::tooltip::text("Unarchive project"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click({
                let path = path.clone();
                cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(SidebarEvent::UnarchiveRepo(path.clone()));
                })
            })
            .child("Unarchive");

        div()
            .id(ElementId::Name(
                format!("archived-repo:{}", repo.path.display()).into(),
            ))
            .debug_selector(move || format!("archived-repo-{index}"))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.08)))
            .on_mouse_down(MouseButton::Right, repo_menu(path.clone(), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(repo.name.clone()),
            )
            .child(unarchive_btn)
            .into_any_element()
    }

    fn render_archived_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let archived_repos: Vec<(usize, &RepoEntry)> = self
            .model
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| self.archived_repos.contains(&r.path))
            .collect();
        if archived_repos.is_empty() {
            return None;
        }
        let count = archived_repos.len();
        let header = self
            .section_header(
                "Archived",
                self.archived_collapsed,
                count,
                SidebarEvent::ToggleArchived,
                div(),
                cx,
            )
            .mt_1()
            .border_t_1()
            .border_color(self.fg.opacity(0.1));

        let rows: Vec<AnyElement> = if self.archived_collapsed {
            Vec::new()
        } else {
            archived_repos
                .into_iter()
                .map(|(i, repo)| self.render_archived_repo(i, repo, cx))
                .collect()
        };

        Some(
            div()
                .id("archived-section")
                .debug_selector(|| "archived-section".into())
                .flex()
                .flex_col()
                .child(header)
                .when(!self.archived_collapsed, |d| d.children(rows))
                .into_any_element(),
        )
    }

    fn agent_display_name(&self, id: &str) -> String {
        self.agents
            .iter()
            .find(|a| a.id == id)
            .map_or_else(|| id.to_owned(), |a| a.name.clone())
    }

    /// A worktree's status icon, active child ring, and tooltip: `None`
    /// (gray) when no agent runs there, `Idle` (yellow) for a live idle
    /// agent, and an outer ring when any child in the worktree is working or
    /// waiting for input.
    pub(crate) fn status_dot(
        &self,
        wt: &WorktreeEntry,
    ) -> (Option<AgentStatus>, Option<AgentStatus>, String) {
        let status = wt.status();
        let live_idle = self.model.sessions.iter().any(|row| {
            row.live_idle()
                && row
                    .cwd
                    .as_ref()
                    .and_then(|cwd| self.model.worktree_for_path(cwd))
                    .is_some_and(|(_, w)| w.path == wt.path)
        });
        let wt_groups: Vec<&ChildGroup> = self
            .child_groups
            .iter()
            .filter(|g| wt.panes.contains(&g.pane))
            .collect();
        let child_ring = child_ring_status(&wt_groups);
        let child_lines: Vec<String> = wt_groups
            .iter()
            .filter_map(|g| {
                let name = self.agent_display_name(&g.agent);
                ChildCounts::of(&g.children).describe_active(&name)
            })
            .collect();
        let (dot, mut tip) = match status {
            AgentStatus::Idle if live_idle => (
                Some(status),
                if child_lines.is_empty() {
                    "A live agent is idle here, ready for another task. Click to go there.".into()
                } else {
                    "A live agent is idle here.\nClick to go there.".into()
                },
            ),
            AgentStatus::Idle => (None, status_tooltip(wt, &self.agents)),
            _ => (Some(status), status_tooltip(wt, &self.agents)),
        };
        if !child_lines.is_empty() {
            let extra = child_lines.join("\n");
            if dot.is_none() {
                tip = format!("{extra}\nClick to go there.");
            } else if let Some(prefix) = tip.strip_suffix("\nClick to go there.") {
                tip = format!("{prefix}\n{extra}\nClick to go there.");
            } else {
                tip = format!("{tip}\n{extra}");
            }
        }
        (dot, child_ring, tip)
    }

    /// A worktree's row; `folder` for the one row of a plain folder.
    fn render_worktree(
        &self,
        wt: &WorktreeEntry,
        repo: &RepoEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = self.fg;
        let path = wt.path.clone();
        let expanded = self.expanded.contains(&wt.path);
        let (dot, child_ring, status_tip) = self.status_dot(wt);
        let name = match &wt.branch {
            _ if repo.folder => "(no git)".to_owned(),
            _ if repo.is_multi_repo() && wt.is_main => "(project folder)".to_owned(),
            Some(branch) => branch.clone(),
            None => "(detached)".to_owned(),
        };
        let b = wt.badges;
        let badge_id = |kind: &str| ElementId::Name(format!("{kind}:{}", wt.path.display()).into());
        let mut badges: Vec<AnyElement> = Vec::new();
        if b.conflicted > 0 {
            badges.push(
                div()
                    .id(badge_id("conflicts"))
                    .text_color(sidebar_mark_color(
                        gpui::rgb(0xf38ba8).into(),
                        fg,
                        self.bg,
                        3.0,
                    ))
                    .tooltip(crate::tooltip::text(conflicts_tooltip(b.conflicted)))
                    .child(format!("!{}", b.conflicted))
                    .into_any_element(),
            );
        }
        if b.dirty_count() > b.conflicted {
            badges.push(
                div()
                    .id(badge_id("dirty"))
                    .text_color(sidebar_mark_color(
                        gpui::rgb(0xf9e2af).into(),
                        fg,
                        self.bg,
                        3.0,
                    ))
                    .tooltip(crate::tooltip::text(dirty_tooltip(&b)))
                    .child(format!("\u{25cf}{}", b.dirty_count() - b.conflicted))
                    .into_any_element(),
            );
        }
        if let (Some(a), Some(bh)) = (b.ahead, b.behind) {
            if a > 0 {
                badges.push(
                    div()
                        .id(badge_id("ahead"))
                        .tooltip(crate::tooltip::text(format!(
                            "{} not pushed.",
                            plural(a, "commit", "commits")
                        )))
                        .child(format!("\u{2191}{a}"))
                        .into_any_element(),
                );
            }
            if bh > 0 {
                badges.push(
                    div()
                        .id(badge_id("behind"))
                        .tooltip(crate::tooltip::text(format!(
                            "{} to pull.",
                            plural(bh, "commit", "commits")
                        )))
                        .child(format!("\u{2193}{bh}"))
                        .into_any_element(),
                );
            }
        }
        if let Some(diff) = wt.diff.as_ref().filter(|d| d.files > 0) {
            let path = wt.path.clone();
            badges.push(
                div()
                    .id(badge_id("diff"))
                    .flex()
                    .flex_row()
                    .gap_0p5()
                    .cursor_pointer()
                    .tooltip(crate::tooltip::text(diff_tooltip(diff)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::OpenDiff(path.clone()));
                    }))
                    .child(
                        div()
                            .text_color(sidebar_mark_color(
                                gpui::rgb(0xa6e3a1).into(),
                                fg,
                                self.bg,
                                4.5,
                            ))
                            .child(format!("+{}", diff.added)),
                    )
                    .child(
                        div()
                            .text_color(sidebar_mark_color(
                                gpui::rgb(0xf38ba8).into(),
                                fg,
                                self.bg,
                                4.5,
                            ))
                            .child(format!("\u{2212}{}", diff.removed)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(pr) = &wt.pr {
            let (icon, color) = pr_badge(pr, self.bg);
            let url = pr.url.clone();
            badges.push(
                div()
                    .id(badge_id("pr"))
                    .text_color(color)
                    .cursor_pointer()
                    .tooltip(crate::tooltip::text(pr_tooltip(pr)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::OpenUrl(url.clone()));
                    }))
                    .flex()
                    .gap_0p5()
                    .child(format!("{}{}", pr_reference(pr).1, icon))
                    .child(div().text_color(fg.opacity(0.8)).child(match pr.checks {
                        CheckState::Success => "✓",
                        CheckState::Failure => "!",
                        CheckState::Pending => "◌",
                        CheckState::None => "",
                    }))
                    .into_any_element(),
            );
        }
        if let Some(busy) = &wt.busy {
            let icon = if busy == "deleting" {
                Icon::Trash
            } else {
                Icon::Busy
            };
            badges.push(
                div()
                    .id(badge_id("busy"))
                    .text_color(fg.opacity(0.6))
                    .tooltip(crate::tooltip::text(busy_tooltip(busy)))
                    .child(vector_icon(icon, fg.opacity(0.6)))
                    .into_any_element(),
            );
        }
        if wt.missing {
            badges.push(
                div()
                    .id(badge_id("missing"))
                    .text_color(sidebar_mark_color(gpui::rgb(0xf38ba8).into(), fg, self.bg, 3.0))
                    .tooltip(crate::tooltip::text(
                        "Folder missing: the worktree's folder was deleted outside git. Right-click to prune it.",
                    ))
                    .child(vector_icon(Icon::Missing, sidebar_mark_color(gpui::rgb(0xf38ba8).into(), fg, self.bg, 3.0)))
                    .into_any_element(),
            );
        }
        if wt.is_merged() && !wt.is_main {
            badges.push(
                div()
                    .id(badge_id("merged"))
                    .text_color(sidebar_mark_color(
                        gpui::rgb(0xa6e3a1).into(),
                        fg,
                        self.bg,
                        3.0,
                    ))
                    .tooltip(crate::tooltip::text(
                        "Merged: the branch's commits are in the default branch.",
                    ))
                    .child(vector_icon(
                        Icon::Merged,
                        sidebar_mark_color(gpui::rgb(0xa6e3a1).into(), fg, self.bg, 3.0),
                    ))
                    .into_any_element(),
            );
        }
        if !wt.panes.is_empty() {
            let n = wt.panes.len();
            badges.push(
                div()
                    .id(badge_id("panes"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_0p5()
                    .text_color(fg.opacity(0.6))
                    .tooltip(crate::tooltip::text(format!(
                        "{} in this worktree.",
                        plural(n, "open pane", "open panes")
                    )))
                    .child(vector_icon(Icon::Panes, fg.opacity(0.6)))
                    .child(n.to_string())
                    .into_any_element(),
            );
        }
        let row = div()
            .id(ElementId::Name(format!("wt:{}", wt.path.display()).into()))
            .debug_selector({
                let p = wt.path.clone();
                move || format!("wt:{}", p.display())
            })
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .pl_4()
            .pr_2()
            .py_0p5()
            .cursor_pointer()
            .when(dot == Some(AgentStatus::WaitingInput), |d| {
                d.bg(waiting_tint(self.fg, self.bg))
            })
            .when(
                self.filter.cursor.as_ref().or(self.selected.as_ref()) == Some(&wt.path),
                |d| d.bg(fg.opacity(SELECTED_ROW)),
            )
            .hover(|s| s.bg(fg.opacity(0.08)))
            .on_click({
                let path = path.clone();
                cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if matches!(event, ClickEvent::Mouse(e) if e.up.button != MouseButton::Left) {
                        return;
                    }
                    if this.filter.active() && !this.filtered_paths().contains(&path) {
                        return;
                    }
                    this.finish_filter(cx);
                    this.select_row(Some(path.clone()), cx);
                    // The rest of a double or triple click belongs to the
                    // same open.
                    if event.click_count() == 1 {
                        cx.emit(SidebarEvent::OpenWorktree(path.clone()));
                    } else {
                        cx.emit(SidebarEvent::RefocusTerminal);
                    }
                })
            })
            .on_mouse_down(MouseButton::Right, {
                let path = path.clone();
                cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(SidebarEvent::WorktreeMenu(path.clone(), e.position));
                })
            })
            .child(
                div()
                    .id(ElementId::Name(
                        format!("wt-exp:{}", wt.path.display()).into(),
                    ))
                    .w_3()
                    .text_color(fg.opacity(0.5))
                    .on_click({
                        let path = path.clone();
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_expanded(&path, cx);
                        })
                    })
                    .child(if wt.sessions.is_empty() {
                        " "
                    } else if expanded {
                        "\u{25be}"
                    } else {
                        "\u{25b8}"
                    }),
            )
            .child(
                div()
                    .id(ElementId::Name(
                        format!("wt-dot:{}", wt.path.display()).into(),
                    ))
                    .flex_shrink_0()
                    .tooltip(crate::tooltip::text(status_tip))
                    .on_click({
                        let path = path.clone();
                        cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(SidebarEvent::JumpToAgent(path.clone()));
                        })
                    })
                    .child(status_icon(dot, child_ring, self.fg, self.bg)),
            )
            .child({
                let label = match wt.note_title() {
                    // With a note, the task is the label and the branch sits
                    // small underneath.
                    Some(title) => div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_xs()
                                .text_color(fg.opacity(0.5))
                                .child(name.clone()),
                        ),
                    None => div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(name.clone()),
                };
                label.when(wt.missing || wt.busy.is_some(), |d| d.opacity(0.55))
            })
            .children(badges.into_iter().map(|b| div().text_xs().child(b)))
            .when_some(wt.note.clone(), |d, note| {
                d.tooltip(crate::tooltip::text(format!("{note}\n\n{name}")))
            });
        let reveal = self.reveal.as_ref() == Some(&wt.path);
        let row = if reveal {
            let scroll = self.project_scroll.clone();
            let path = wt.path.clone();
            let this = cx.entity().downgrade();
            div()
                .child(row)
                .on_children_prepainted(move |bounds, window, _| {
                    let Some(target) = bounds.first().copied() else {
                        return;
                    };
                    let viewport = scroll.bounds();
                    // Reserve the repository context strip at the upper edge.
                    // Fully visible rows retain their exact scroll offset.
                    let top = viewport.top() + gpui::px(REPO_CONTEXT_HEIGHT);
                    let delta = if target.top() < top {
                        top - target.top()
                    } else if target.bottom() > viewport.bottom() {
                        viewport.bottom() - target.bottom()
                    } else {
                        gpui::px(0.0)
                    };
                    let scroll = scroll.clone();
                    let path = path.clone();
                    let this = this.clone();
                    let measured_at = scroll.offset();
                    window.on_next_frame(move |_, cx| {
                        let _ = this.update(cx, |s, cx| {
                            if s.reveal.as_ref() != Some(&path) {
                                return;
                            }
                            // Frames drawn before an earlier move applied
                            // measured against the old offset; the frame
                            // after that move measures again.
                            if scroll.offset() != measured_at {
                                return;
                            }
                            let mut offset = scroll.offset();
                            offset.y =
                                (offset.y + delta).clamp(-scroll.max_offset().y, gpui::px(0.0));
                            let moved = offset != scroll.offset();
                            if moved {
                                scroll.set_offset(offset);
                                cx.notify();
                            }
                            // A row listed just now makes PROJECT taller than
                            // the last frame knew, so one move can stop short:
                            // the next frame measures again. The reveal ends
                            // when the list cannot move further or the row
                            // needed less than a pixel, so pixel rounding can
                            // never keep it redrawing.
                            if !moved || delta.abs() < gpui::px(1.0) {
                                s.reveal = None;
                            }
                        });
                    });
                })
                .into_any_element()
        } else {
            row.into_any_element()
        };
        let mut col = div().flex().flex_col().child(row);
        if repo.is_multi_repo() && !wt.is_main {
            col = col.child(self.render_member_chips(wt, cx));
        }
        if let Some(err) = &wt.error {
            col = col.child(
                div()
                    .id(ElementId::Name(
                        format!("wt-err:{}", wt.path.display()).into(),
                    ))
                    .pl_8()
                    .pr_2()
                    .text_xs()
                    .text_color(sidebar_mark_color(
                        gpui::rgb(0xf38ba8).into(),
                        fg,
                        self.bg,
                        3.0,
                    ))
                    .cursor_pointer()
                    .on_click({
                        let path = path.clone();
                        cx.listener(move |this, _, _, cx| {
                            if let Some(w) = this.model.worktree_mut(&path) {
                                w.error = None;
                            }
                            cx.notify();
                        })
                    })
                    .child(err.clone()),
            );
        }
        if expanded {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            for session in wt.sessions.iter().take(8) {
                col = col.child(self.render_session(&path, session, now, cx));
            }
        }
        col.into_any_element()
    }
}

impl SidebarView {
    /// The repositories of a multi-repo worktree under its row: each one's
    /// agent status and git state, opened or acted on like its own row.
    fn render_member_chips(&self, task: &WorktreeEntry, cx: &mut Context<Self>) -> AnyElement {
        let (fg, bg) = (self.fg, self.bg);
        let chips = task.members.iter().map(|member| {
            let name = member
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let entry = self
                .model
                .worktree_for_path(member)
                .map(|(_, w)| w)
                .filter(|w| w.path == *member);
            let mut chip = div()
                .id(ElementId::Name(
                    format!("member:{}", member.display()).into(),
                ))
                .debug_selector({
                    let m = member.clone();
                    move || format!("member:{}", m.display())
                })
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(fg.opacity(0.18))
                .text_xs()
                .cursor_pointer()
                .hover(|s| s.bg(fg.opacity(0.1)))
                .when(self.selected.as_ref() == Some(member), |d| {
                    d.bg(fg.opacity(SELECTED_ROW))
                })
                .on_click({
                    let member = member.clone();
                    cx.listener(move |this, event: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if matches!(event, ClickEvent::Mouse(e) if e.up.button != MouseButton::Left)
                        {
                            return;
                        }
                        this.select_row(Some(member.clone()), cx);
                        if event.click_count() == 1 {
                            this.finish_filter(cx);
                            cx.emit(SidebarEvent::OpenWorktree(member.clone()));
                        }
                    })
                })
                .on_mouse_down(MouseButton::Right, {
                    let member = member.clone();
                    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::WorktreeMenu(member.clone(), e.position));
                    })
                });
            let mut tip = vec![format!("{name}: {}", member.display())];
            if let Some(w) = entry {
                let (dot, ring, status) = self.status_dot(w);
                if dot.is_some() || ring.is_some() {
                    chip = chip.child(status_icon(dot, ring, fg, bg));
                    tip.push(status);
                }
                chip = chip.child(name.clone());
                let b = w.badges;
                if b.dirty_count() > 0 {
                    let color = if b.conflicted > 0 {
                        gpui::rgb(0xf38ba8).into()
                    } else {
                        gpui::rgb(0xf9e2af).into()
                    };
                    chip = chip.child(
                        div()
                            .text_color(sidebar_mark_color(color, fg, bg, 3.0))
                            .child(format!("\u{25cf}{}", b.dirty_count())),
                    );
                    tip.push(dirty_tooltip(&b));
                }
                if let Some(a) = b.ahead.filter(|a| *a > 0) {
                    chip = chip.child(format!("\u{2191}{a}"));
                    tip.push(format!("{} not pushed.", plural(a, "commit", "commits")));
                }
                if let Some(pr) = &w.pr {
                    let (icon, color) = pr_badge(pr, bg);
                    chip = chip.child(
                        div()
                            .text_color(color)
                            .child(format!("{}{icon}", pr_reference(pr).1)),
                    );
                    tip.push(pr_tooltip(pr));
                }
                if w.is_merged() {
                    let color = sidebar_mark_color(gpui::rgb(0xa6e3a1).into(), fg, bg, 3.0);
                    chip = chip.child(vector_icon(Icon::Merged, color));
                    tip.push("Merged into the default branch.".into());
                }
                if let Some(busy) = &w.busy {
                    chip = chip.child(vector_icon(
                        if busy == "deleting" {
                            Icon::Trash
                        } else {
                            Icon::Busy
                        },
                        fg.opacity(0.6),
                    ));
                    tip.push(busy_tooltip(busy));
                }
                if !w.panes.is_empty() {
                    chip = chip.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .text_color(fg.opacity(0.6))
                            .child(vector_icon(Icon::Panes, fg.opacity(0.6)))
                            .child(w.panes.len().to_string()),
                    );
                }
            } else {
                chip = chip.opacity(0.55).child(name.clone());
                tip.push("Not listed yet.".into());
            }
            chip.tooltip(crate::tooltip::text(tip.join("\n")))
        });
        div()
            .id(ElementId::Name(
                format!("members:{}", task.path.display()).into(),
            ))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .pl_8()
            .pr_2()
            .pb_1()
            .children(chips)
            .into_any_element()
    }
}

/// A right-click on a repository's header, or on the sticky name standing in
/// for it, opens that repository's menu.
fn repo_menu(
    path: PathBuf,
    cx: &mut Context<SidebarView>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
        cx.emit(SidebarEvent::RepoMenu(path.clone(), e.position));
    })
}

/// "1 commit" / "3 commits".
fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn diff_tooltip(d: &DiffSummary) -> String {
    format!(
        "{} against {}: {} added, {} removed.\nClick to view the diff.",
        plural(d.files, "file changed", "files changed"),
        d.base,
        plural(d.added, "line", "lines"),
        d.removed
    )
}

fn conflicts_tooltip(n: usize) -> String {
    format!("{} with merge conflicts.", plural(n, "file", "files"))
}

fn dirty_tooltip(b: &GitBadges) -> String {
    format!(
        "{} (uncommitted or untracked).",
        plural(
            b.dirty_count() - b.conflicted,
            "changed file",
            "changed files"
        )
    )
}

/// `host/owner/repo` from a pull request URL such as
/// `https://github.example.com/owner/repo/pull/5`.
fn pr_location(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let mut parts = rest.split('/');
    let host = parts.next().filter(|h| !h.is_empty())?;
    let path: Vec<&str> = parts.collect();
    // GitHub `/pull/N`, GitLab `/-/merge_requests/N`, Gitea `/pulls/N`.
    let cut = path
        .iter()
        .position(|p| matches!(*p, "pull" | "pulls" | "-" | "merge_requests"))?;
    let number = path.last()?;
    if cut == 0 || number.parse::<u64>().is_err() {
        return None;
    }
    Some(format!("{host}/{}", path[..cut].join("/")))
}

/// "PR" and `#5`, or "MR" and `!5` for a GitLab merge request.
fn pr_reference(pr: &PrInfo) -> (&'static str, String) {
    if pr.url.contains("/-/merge_requests/") {
        ("MR", format!("!{}", pr.number))
    } else {
        ("PR", format!("#{}", pr.number))
    }
}

/// What a pull request badge means, and where it points.
fn pr_tooltip(pr: &PrInfo) -> String {
    let state = match (pr.state, pr.checks) {
        (PrState::Merged, _) => "merged",
        (PrState::Closed, _) => "closed without merging",
        (PrState::Open, CheckState::Success) => "open, checks passed",
        (PrState::Open, CheckState::Failure) => "open, checks failed",
        (PrState::Open, CheckState::Pending) => "open, checks running",
        (PrState::Open, CheckState::None) => "open, no checks",
    };
    let (kind, reference) = pr_reference(pr);
    let mut text = format!("{kind} {reference} {state}. Click to open.");
    if let Some(location) = pr_location(&pr.url) {
        text.push('\n');
        text.push_str(&location);
        text.push_str(&reference);
    }
    text
}

/// The status dot's tooltip: each busy agent, most urgent first.
fn status_tooltip(wt: &WorktreeEntry, labels: &[AgentLabel]) -> String {
    let mut agents: Vec<(&String, AgentStatus)> = wt
        .agents
        .iter()
        .map(|(id, s)| (id, *s))
        .filter(|(_, s)| *s != AgentStatus::Idle)
        .collect();
    if agents.is_empty() {
        return "No agent is active here.".into();
    }
    agents.sort_by_key(|(_, s)| std::cmp::Reverse(s.urgency()));
    let lines: Vec<String> = agents
        .into_iter()
        .map(|(id, status)| {
            let name = labels
                .iter()
                .find(|a| a.id == *id)
                .map_or(id.as_str(), |a| a.name.as_str());
            match status {
                AgentStatus::Working => format!("{name} is working."),
                AgentStatus::WaitingInput => format!("{name} is waiting for input."),
                AgentStatus::Review => format!("{name} finished; not looked at yet."),
                AgentStatus::Idle => unreachable!(),
            }
        })
        .collect();
    format!("{}\nClick to go there.", lines.join("\n"))
}

impl SidebarView {
    /// One past session: agent label, first prompt, message count and time
    /// since the last message; "Resume" on hover.
    fn render_session(
        &self,
        worktree: &std::path::Path,
        session: &SessionEntry,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = self.fg;
        let pick = SessionPick {
            worktree: worktree.to_path_buf(),
            agent: session.agent.clone(),
            session: session.id.clone(),
        };
        let picked = self.picked.contains(&pick);
        let label = self.agents.iter().find(|a| a.id == session.agent);
        let (short, name, color) = match label {
            Some(l) => (l.short.clone(), l.name.clone(), self.readable(l.color)),
            None => (
                session.agent.clone(),
                session.agent.clone(),
                fg.opacity(0.5),
            ),
        };
        let group: gpui::SharedString = format!("sess:{}", session.id).into();
        let messages = match session.message_count {
            1 => "1 message".to_owned(),
            n => format!("{n} messages"),
        };
        div()
            .id(ElementId::Name(group.clone()))
            .group(group.clone())
            .flex()
            .flex_row()
            .gap_1()
            .pl_8()
            .pr_2()
            .py_0p5()
            .text_xs()
            .text_color(fg.opacity(0.75))
            .cursor_pointer()
            .when(picked, |d| d.bg(fg.opacity(SELECTED_ROW)))
            .hover(|s| s.bg(fg.opacity(0.08)))
            .tooltip(crate::tooltip::text(format!(
                "{name}, {messages}.{}\nClick to resume in a new tab; \
                 cmd-click to pick several and resume them side by side.",
                usage_lines(&session.usage)
            )))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                if e.modifiers().platform {
                    this.toggle_pick(pick.clone(), cx);
                } else {
                    this.picked.clear();
                    cx.emit(SidebarEvent::ResumeSessions(vec![pick.clone()]));
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id(ElementId::Name(format!("sess-agent:{}", session.id).into()))
                    .flex_shrink_0()
                    .text_color(color)
                    .tooltip(crate::tooltip::text(name.clone()))
                    .child(short),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(session.snippet.clone()),
            )
            // Hover swaps the count and age for "Resume". Only visibility
            // changes: hover is decided separately in prepaint and paint, and
            // a child that appears between the two (display none to block)
            // is painted without being prepainted, which panics in GPUI.
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .text_color(fg.opacity(0.5))
                            .group_hover(group.clone(), |s| s.invisible())
                            .child(if session.usage.is_empty() {
                                session.message_count.to_string()
                            } else {
                                chda_core::agents::compact_tokens(session.usage.total())
                            })
                            .child(relative_age(now, session.last_active_at)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .pl_1()
                            .invisible()
                            .text_color(fg)
                            // The hovered row's color, so a short age does
                            // not let the prompt show through.
                            .bg(blend(self.bg, fg, 0.08))
                            .group_hover(group, |s| s.visible())
                            .child("Resume"),
                    ),
            )
            .into_any_element()
    }

    /// Add a session to the ones to resume together, or take it out.
    pub fn toggle_pick(&mut self, pick: SessionPick, cx: &mut Context<Self>) {
        if let Some(i) = self.picked.iter().position(|p| *p == pick) {
            self.picked.remove(i);
        } else {
            self.picked.push(pick);
        }
        cx.notify();
    }

    /// Resume the picked sessions together.
    pub fn resume_picked(&mut self, cx: &mut Context<Self>) {
        let picked = std::mem::take(&mut self.picked);
        if !picked.is_empty() {
            cx.emit(SidebarEvent::ResumeSessions(picked));
        }
        cx.notify();
    }
}

impl Focusable for SidebarView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The id part shared by a Sessions row's element ids and debug selectors.
fn session_id(key: SessionKey) -> String {
    match key {
        SessionKey::Pane(pane) => format!("pane-{}", pane.raw()),
        SessionKey::Tab(tab) => format!("tab-{tab:?}"),
    }
}

impl SidebarView {
    /// A conversation's picture before its name. A click opens the enlarged
    /// preview and only that: the row underneath is not activated.
    fn render_row_identicon(
        &self,
        id: &str,
        identity: SessionIdentity,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon = identity.identicon();
        let color = identicon_color(&icon, self.fg, self.bg);
        let picture = identicon_element(
            &icon,
            gpui::px(ROW_IDENTICON_CELL),
            color,
            self.fg.opacity(0.08),
        );
        let selector = format!("session-identicon-{id}");
        div()
            .id(ElementId::Name(format!("session-identicon:{id}").into()))
            .debug_selector(move || selector.clone())
            .flex_shrink_0()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ShowIdenticon(identity.clone(), e.position()));
            }))
            .child(picture)
            .into_any_element()
    }

    /// One Sessions row: status icon, label, what it is, activity age and,
    /// for terminals and agents, a close button. Child agents follow it.
    fn render_session_row(
        &self,
        row: &SessionRow,
        focused: bool,
        children: Vec<&ChildGroup>,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = self.fg;
        let key = row.key;
        let id = session_id(key);
        let picture = row.identity.clone().filter(|_| self.pictures_fit());
        let picture_slot = self.pictures_fit()
            && row
                .agent
                .as_deref()
                .is_some_and(|a| ["claude", "codex"].contains(&a));
        let agent_label = row
            .agent
            .as_ref()
            .and_then(|agent| self.agents.iter().find(|a| a.id == *agent));
        let agent_name = row
            .agent
            .as_ref()
            .map(|agent| agent_label.map_or_else(|| agent.clone(), |a| a.name.clone()));
        // Agents show their short label in their color; the hover hint
        // names them.
        let (kind, kind_color) = match (row.kind, agent_label) {
            (SessionKind::Agent, Some(a)) => (a.short.clone(), self.readable(a.color)),
            (SessionKind::Agent, None) => (
                agent_name.clone().unwrap_or_else(|| "Agent".into()),
                fg.opacity(0.5),
            ),
            (SessionKind::Terminal, _) => ("Terminal".into(), fg.opacity(0.5)),
            (SessionKind::View(_), _) => ("View".into(), fg.opacity(0.5)),
        };
        // Branch names read with their repository; an alias stands alone.
        let label = match (&row.repo, &row.branch) {
            (Some(repo), Some(branch)) if row.title == *branch => format!("{repo} / {branch}"),
            _ => row.title.clone(),
        };
        let place = match (row.kind, &agent_name) {
            (SessionKind::Agent, Some(name)) => {
                format!(
                    "{name} \u{b7} {} \u{b7} pane {}",
                    row.tab_title, row.pane_index
                )
            }
            _ => row.tab_title.clone(),
        };
        let child_ring = child_ring_status(&children);
        let mut status_tip = if !children.is_empty() {
            format!("Parent: {}", row.status_label())
        } else {
            row.status_label().to_string()
        };
        for group in &children {
            let counts = ChildCounts::of(&group.children);
            let name = self.agent_display_name(&group.agent);
            status_tip.push('\n');
            status_tip.push_str(&counts.describe(&name));
        }
        let tooltip = format!("{label}\n{}\n{place}\n{status_tip}", row.location());
        let idle_for = (row.live_idle() && row.since > 0 && child_ring.is_none())
            .then(|| activity_age(now, row.since));
        let close = match row.kind {
            SessionKind::Terminal => Some((
                format!("session-close-tab-{:?}", row.tab),
                "Close terminal tab",
                SidebarEvent::CloseTab(row.tab),
            )),
            SessionKind::Agent => match key {
                SessionKey::Pane(pane) => Some((
                    format!("session-close-pane-{}", pane.raw()),
                    "Close agent pane",
                    SidebarEvent::ClosePane(pane),
                )),
                SessionKey::Tab(_) => None,
            },
            _ => None,
        };
        let click = match key {
            SessionKey::Pane(pane) => SidebarEvent::FocusPane(pane),
            SessionKey::Tab(tab) => SidebarEvent::FocusTab(tab),
        };
        let line = div()
            .id(ElementId::Name(format!("session:{id}").into()))
            .debug_selector({
                let id = id.clone();
                move || format!("session-{id}")
            })
            .when(row.status == Some(AgentStatus::WaitingInput), |d| {
                d.bg(waiting_tint(self.fg, self.bg))
            })
            .when(focused, |d| d.bg(fg.opacity(SELECTED_ROW)))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.08)))
            .tooltip(crate::tooltip::text(tooltip))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone())))
            .when(!matches!(row.kind, SessionKind::View(_)), |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::SessionMenu(key, e.position));
                    }),
                )
            })
            .child(
                div()
                    .id(ElementId::Name(format!("session-status:{id}").into()))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("session-status-{id}")
                    })
                    .flex_shrink_0()
                    .tooltip(crate::tooltip::text(status_tip))
                    .child(status_icon(row.status, child_ring, self.fg, self.bg)),
            )
            .when_some(picture.clone(), |d, identity| {
                d.child(self.render_row_identicon(&id, identity, cx))
            })
            .when(picture_slot && picture.is_none(), |d| {
                d.child(div().id(ElementId::Name(format!("session-identity-pending:{id}").into()))
                    .debug_selector({ let id = id.clone(); move || format!("session-identity-pending-{id}") })
                    .flex_shrink_0().size(gpui::px(ROW_IDENTICON_CELL * 5.0))
                    .flex().items_center().justify_center()
                    .tooltip(crate::tooltip::text("Session ID not yet available. Claude Code and Codex pictures appear once the provider reports a session ID."))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(crate::ui_icon::icon(crate::ui_icon::Icon::Session, fg.opacity(0.5))))
            })
            // The label keeps a readable width; what the row is gives way first.
            .child(
                div()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("session-label-{id}")
                    })
                    .flex_1()
                    .min_w(gpui::px(if picture_slot {
                        SESSION_LABEL_MIN - ROW_IDENTICON_SLOT
                    } else {
                        SESSION_LABEL_MIN
                    }))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
            .when(!(self.narrow_sessions() && !children.is_empty()), |d| {
                d.child(
                    div()
                        .debug_selector({
                            let id = id.clone();
                            move || format!("session-kind-{id}")
                        })
                        .text_xs()
                        // An agent's two-letter badge never shrinks; words may.
                        .when(agent_label.is_some(), |d| d.flex_shrink_0())
                        .when(agent_label.is_none(), |d| d.flex_shrink_1())
                        .min_w_0()
                        .max_w(gpui::px(96.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(kind_color)
                        .child(kind),
                )
            })
            // Child agents stay on the parent's row, clipped before the
            // label, number and age when the sidebar is narrow (#246).
            .children(
                children
                    .into_iter()
                    .map(|group| self.render_child_summary(group, cx)),
            )
            .when(row.kind == SessionKind::Agent && row.shares_tab, |d| {
                d.child(
                    div()
                        .id(ElementId::Name(format!("session-number:{id}").into()))
                        .debug_selector({
                            let id = id.clone();
                            move || format!("session-number-{id}")
                        })
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(fg.opacity(0.7))
                        .child(format!("#{}", row.pane_index)),
                )
            })
            .child(
                div()
                    .id(ElementId::Name(format!("activity-age:{id}").into()))
                    .debug_selector({ let id = id.clone(); move || format!("activity-age-{id}") })
                    .w(gpui::px(34.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_xs()
                    .text_color(fg.opacity(0.5))
                    .tooltip(crate::tooltip::text({
                        let mut text = match row.previous_activity {
                            Some(at) => format!(
                                "Last input/output: {} ago\nPrevious work before restart: {} ago",
                                activity_age(now, row.last_activity),
                                activity_age(now, at)
                            ),
                            None => "Time since the last terminal input or PTY output".into(),
                        };
                        if let Some(age) = &idle_for {
                            text.push_str(&format!("\nReady for another task for {age}"));
                        }
                        text
                    }))
                    .child(session_activity_age(
                        if child_ring == Some(AgentStatus::Working) {
                            Some(AgentStatus::Working)
                        } else {
                            row.status
                        },
                        now,
                        row.last_activity,
                    )),
            )
            .when_some(close, |d, (selector, tip, event)| {
                d.child(
                    div()
                        .id(ElementId::Name(selector.clone().into()))
                        .debug_selector(move || selector.clone())
                        .flex_shrink_0()
                        .px_1()
                        .rounded_sm()
                        .text_color(fg.opacity(0.7))
                        .hover(|s| s.bg(fg.opacity(0.15)))
                        .tooltip(crate::tooltip::text(tip))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(event.clone());
                        }))
                        .child("\u{00d7}"),
                )
            });
        line.into_any_element()
    }
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_interaction_safety(cx.has_active_drag());
        let fg = self.fg;
        let empty = self.model.repos.is_empty();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let focused = self.focused_session();
        // A child group sits under its parent pane's row, else under the
        // first row of the parent's tab.
        let parents: Vec<(SessionKey, &ChildGroup)> = self
            .child_groups
            .iter()
            .filter_map(|g| {
                let rows = &self.model.sessions;
                let own = SessionKey::Pane(g.pane);
                let key = if rows.iter().any(|r| r.key == own) {
                    Some(own)
                } else {
                    rows.iter().find(|r| r.tab == g.tab).map(|r| r.key)
                };
                key.map(|key| (key, g))
            })
            .collect();
        let sessions: Vec<AnyElement> = if self.sessions_collapsed {
            Vec::new()
        } else {
            self.model
                .sessions
                .iter()
                .map(|row| {
                    let children = parents
                        .iter()
                        .filter(|(key, _)| *key == row.key)
                        .map(|(_, g)| *g)
                        .collect();
                    self.render_session_row(row, focused == Some(row.key), children, now, cx)
                })
                .collect()
        };
        let sort_label = match self.session_sort {
            chda_config::SessionSortMode::Custom => "Custom",
            chda_config::SessionSortMode::Alphabetical => "A–Z",
            chda_config::SessionSortMode::Creation => "Recent",
        };
        let session_sort_toggle = div()
            .id("session-sort-toggle")
            .debug_selector(|| "session-sort-toggle".into())
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.15)))
            .tooltip(crate::tooltip::text(
                "Switch Sessions sorting between Custom, Alphabetical (A–Z), and Creation time (Recent)",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ToggleSessionSort);
            }))
            .child(sort_label);
        let label_toggle = div()
            .id("sessions-label-toggle")
            .debug_selector(|| "sessions-label-toggle".into())
            .px_1()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.08)))
            .tooltip(crate::tooltip::text(
                "Switch Sessions labels between branch aliases and branch names",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ToggleActiveLabel)
            }))
            .child(match self.active_label {
                chda_config::ActiveLabel::Alias => "Alias",
                chda_config::ActiveLabel::Branch => "Branch",
            });
        let sessions_actions = div()
            .flex()
            .items_center()
            .gap_1()
            .child(session_sort_toggle)
            .child(label_toggle);
        let sessions_header = self.section_header(
            "Sessions",
            self.sessions_collapsed,
            self.model.sessions.len(),
            SidebarEvent::ToggleSessions,
            sessions_actions,
            cx,
        );
        // Sessions takes what it needs up to 40% of the sidebar, or the
        // room PROJECT leaves when collapsed; it scrolls on its own.
        let sessions_list = div()
            .id("sessions-list")
            .debug_selector(|| "sessions-list".into())
            .flex()
            .flex_col()
            .min_h_0()
            .flex_shrink_1()
            .when(!self.project_collapsed || self.filter.temporary, |d| {
                d.max_h(relative(0.4))
            })
            .overflow_y_scroll()
            .track_scroll(&self.sessions_scroll)
            .children(sessions)
            .when(self.model.sessions.is_empty(), |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(fg.opacity(0.5))
                        .child("No open sessions"),
                )
            });
        let add_repo = div()
            .id("add-repo")
            .debug_selector(|| "add-repo".into())
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.15)))
            .tooltip(crate::tooltip::text(crate::platform::shortcut_hint(
                "Add a repository (cmd-shift-o)",
            )))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::AddRepo);
            }))
            .child(if self.width.is_some_and(|w| w < 240.0) {
                "+"
            } else {
                "+ repo"
            });
        // One bulk disclosure for every repository; with fewer than two
        // the repository's own header does the same.
        let collapse = self.any_repo_expanded();
        let sidebar = cx.entity().downgrade();
        let bulk = (self.model.repos.len() >= 2).then(|| {
            let icon = if collapse {
                Icon::CollapseAll
            } else {
                Icon::ExpandAll
            };
            // GPUI may build a hint from the frame before a click, so its
            // text comes from the state at that moment.
            let tip = move |window: &mut Window, cx: &mut gpui::App| {
                let collapse = sidebar
                    .upgrade()
                    .is_some_and(|s| s.read(cx).any_repo_expanded());
                crate::tooltip::text(if collapse {
                    "Collapse all repositories"
                } else {
                    "Expand all repositories"
                })(window, cx)
            };
            div()
                .id("repos-bulk-toggle")
                .debug_selector(|| "repos-bulk-toggle".into())
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(fg.opacity(0.15)))
                .tooltip(tip)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |s, _, window, cx| {
                    cx.stop_propagation();
                    crate::tooltip::dismiss(window, cx);
                    s.set_all_repos_collapsed(collapse, cx);
                }))
                .child(vector_icon(icon, fg.opacity(0.6)))
        });
        let sort_label = match self.project_sort {
            chda_config::ProjectSortMode::Alphabetical => "A–Z",
            chda_config::ProjectSortMode::Custom => "Custom",
        };
        let sort_toggle = div()
            .id("project-sort-toggle")
            .debug_selector(|| "project-sort-toggle".into())
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.bg(fg.opacity(0.15)))
            .tooltip(crate::tooltip::text(
                "Switch project sorting between Alphabetical (A–Z) and Custom order",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ToggleProjectSort);
            }))
            .child(sort_label);
        let sessions_first_active = self.project_sessions_first;
        let sessions_first_toggle = div()
            .id("project-sessions-first-toggle")
            .debug_selector(|| "project-sessions-first-toggle".into())
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .when(sessions_first_active, |d| {
                d.bg(fg.opacity(0.18)).text_color(fg)
            })
            .when(!sessions_first_active, |d| {
                d.hover(|s| s.bg(fg.opacity(0.15)))
            })
            .tooltip(crate::tooltip::text(if sessions_first_active {
                "Projects with open sessions first: on"
            } else {
                "Projects with open sessions first: off"
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ToggleProjectSessionsFirst);
            }))
            .child(vector_icon(
                Icon::Session,
                if sessions_first_active {
                    fg
                } else {
                    fg.opacity(0.5)
                },
            ));
        let project_buttons = div()
            .flex()
            .items_center()
            .gap_1()
            .child(sort_toggle)
            .child(sessions_first_toggle)
            .children(bulk)
            .child(
                div()
                    .id("add-section")
                    .debug_selector(|| "add-section".into())
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(fg.opacity(0.15)))
                    .tooltip(crate::tooltip::text("Create a project section"))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::EditSection(None));
                    }))
                    .child(vector_icon(Icon::SectionAdd, fg.opacity(0.7))),
            )
            .child(add_repo);
        let active_repos_count = self
            .model
            .repos
            .iter()
            .filter(|r| !self.archived_repos.contains(&r.path))
            .count();
        let project_header = self
            .section_header(
                "Projects",
                self.project_collapsed && !self.filter.temporary,
                active_repos_count,
                SidebarEvent::ToggleProject,
                project_buttons,
                cx,
            )
            .mt_1()
            .border_t_1()
            .border_color(fg.opacity(0.1));
        let repo_groups = self.render_project_groups(cx);
        let project = div().flex().flex_col().pl_2()
            .when(!self.picked.is_empty(), |d| {
                let count = self.picked.len();
                let accent = status_color(Some(AgentStatus::Working), fg, self.bg);
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .items_center()
                        .mx_2()
                        .mb_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(fg.opacity(0.1))
                        .text_xs()
                        .child(
                            div()
                                .id("resume-picked")
                                .flex_1()
                                .cursor_pointer()
                                .hover(move |s| s.text_color(accent))
                                .on_click(cx.listener(|this, _, _, cx| this.resume_picked(cx)))
                                .child(match count {
                                    1 => "Resume 1 session".to_owned(),
                                    n => format!("Resume {n} sessions side by side"),
                                }),
                        )
                        .child(
                            div()
                                .id("clear-picked")
                                .cursor_pointer()
                                .text_color(fg.opacity(0.6))
                                .hover(|s| s.text_color(fg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picked.clear();
                                    cx.notify();
                                }))
                                .child("Clear"),
                        ),
                )
            })
            .when(!self.sessions_loaded && !empty, |d| {
                d.child(
                    div()
                        .px_2()
                        .pb_1()
                        .text_xs()
                        .text_color(fg.opacity(0.5))
                        .child("Loading agent sessions\u{2026}"),
                )
            })
            .child(repo_groups)
            .when(self.filter.active() && self.matched_projects()==0,|d|d.child(div().px_2().py_1().text_xs().child("No matching projects. Clear the filter or try another name.")))
            .when(empty && !self.filter.active(), |d| {
                d.child(
                    div()
                        .px_2()
                        .py_2()
                        .text_xs()
                        .text_color(fg.opacity(0.5))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Get started")
                        .child("1. Add a repository: \"+ repo\", cmd-shift-o, or drop its folder here.")
                        .child("2. Click \"+\" next to it and name a branch to create a worktree.")
                        .child("3. Right-click the worktree to open a terminal or run Claude Code / Codex."),
                )
            });
        // PROJECT's own viewport: navigation reveals, drag auto-scroll and
        // the sticky repository name all work inside it.
        let sticky = self
            .sticky_repo
            .as_ref()
            .and_then(|path| self.model.repos.iter().find(|r| &r.path == path));
        // Leave room for the sticky header, main worktree and first
        // branch, even on a short window with many open sessions.
        let project_region = div()
            .relative()
            .flex_1()
            .min_h(gpui::px(REPO_CONTEXT_HEIGHT + 2.0 * 28.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("project-list")
                    .when(self.filter.active(), |d| {
                        // A press on a temporary heading must not take Escape
                        // or the next typed character away from the filter.
                        d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    })
                    .debug_selector(|| "project-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.project_scroll)
                    .on_drag_move(
                        cx.listener(|this, e: &gpui::DragMoveEvent<RepoDrag>, _, cx| {
                            this.scroll_while_dragging(e, cx)
                        }),
                    )
                    .on_drag_move(cx.listener(|this, e, _, cx| this.scroll_section_drag(e, cx)))
                    .child(project),
            )
            .when_some(sticky, |d, repo| {
                let hovered = blend(self.bg, fg, 0.08);
                let path = repo.path.clone();
                d.child(
                    div()
                        .id("sticky-repo-context")
                        .debug_selector(|| "sticky-repo-context".into())
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(gpui::px(REPO_CONTEXT_HEIGHT))
                        .flex()
                        .items_center()
                        .px_3()
                        .bg(self.bg)
                        .border_b_1()
                        .border_color(fg.opacity(0.15))
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        // It stands in for the repository's header: the rows
                        // scrolled underneath get no clicks or hover, and the
                        // wheel still scrolls PROJECT.
                        .block_mouse_except_scroll()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hovered))
                        .tooltip(crate::tooltip::text(
                            repo.path.to_string_lossy().into_owned(),
                        ))
                        .on_click({
                            let path = path.clone();
                            cx.listener(move |this, _, _, cx| {
                                // Collapsed, the repository is just its header,
                                // which starts above PROJECT's top: scroll it
                                // back into view where the sticky name was.
                                let scroll = &this.project_scroll;
                                let mut offset = scroll.offset();
                                offset.y =
                                    (offset.y + this.sticky_overhang.get()).min(gpui::px(0.0));
                                scroll.set_offset(offset);
                                this.toggle_repo(&path, cx);
                            })
                        })
                        .on_mouse_down(MouseButton::Right, repo_menu(path, cx))
                        .child(repo.name.clone()),
                )
            });
        div()
            .id("sidebar")
            .debug_selector(|| "sidebar".into())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.bg)
            .text_color(fg)
            .text_sm()
            .on_drag_move(cx.listener(|this, e, _, cx| this.dragged.track(e, cx)))
            .child(sessions_header)
            .when(!self.sessions_collapsed, |d| d.child(sessions_list))
            .child(project_header)
            .when(!self.project_collapsed || self.filter.temporary, |d| {
                d.child(
                    self.filter_bar(cx)
                        .when(window.viewport_size().height < gpui::px(420.0), |d| {
                            d.py_0()
                        }),
                )
            })
            .children(self.render_section_editor())
            .when(!self.project_collapsed || self.filter.temporary, |d| {
                d.child(project_region)
            })
            .children(self.render_archived_section(cx))
            .child(crate::external_drop::catcher(
                cx.entity(),
                |v: &mut Self| &mut v.dragged,
                |this, paths, window, cx| {
                    let folders: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_dir()).collect();
                    if !folders.is_empty() {
                        let position = window.mouse_position();
                        let target = if this.project_collapsed
                            || !this.project_scroll.bounds().contains(&position)
                        {
                            None
                        } else {
                            this.section_drop_targets
                                .borrow()
                                .iter()
                                .find(|(_, bounds)| bounds.contains(&position))
                                .map(|(id, _)| id.clone())
                        };
                        if let Some(section) = target {
                            cx.emit(SidebarEvent::AddReposToSection(folders, section));
                        } else {
                            cx.emit(SidebarEvent::AddRepos(folders));
                        }
                    }
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_usage_tooltip() {
        use chda_core::agents::{ModelUsage, Usage};
        assert_eq!(usage_lines(&Usage::default()), "");
        let mut u = Usage::default();
        u.add(&ModelUsage {
            model: "claude-opus-5-5".into(),
            input: 30_000,
            cache_write_1h: 210_000,
            cache_read: 950_000,
            output: 20_000,
            ..Default::default()
        });
        assert_eq!(
            usage_lines(&u),
            "\n1.2M tokens: 30K in, 210K cache write, 950K cache read, 20K out\n\u{2248} $2.39 at API list prices (claude-opus-5-5). Subscriptions are not billed per token."
        );
        u.limit = Some(chda_core::agents::LimitUsage {
            used_percent: 34,
            window_minutes: 10_080,
        });
        assert!(
            usage_lines(&u)
                .ends_with("Plan limit: 34% of the weekly window used at the last turn.")
        );
    }

    #[test]
    fn child_counts_never_claim_zero_working_and_keep_waiting_apart() {
        use chda_core::agents::{ChildActivity, ChildEvent, ChildState};
        let counts = |states: &[ChildState]| {
            let children: Vec<_> = states
                .iter()
                .enumerate()
                .map(|(i, &state)| ChildActivity {
                    agent: "codex".into(),
                    parent: "parent".into(),
                    child: ChildEvent {
                        id: format!("child-{i}"),
                        label: None,
                        state,
                        started: false,
                    },
                    observed_at: 1,
                })
                .collect();
            ChildCounts::of(&children).describe("Codex")
        };
        use ChildState::*;
        let tail = ". Right-click for details.";
        assert_eq!(
            counts(&[TurnComplete]),
            format!("Codex: 0 working, 1 child{tail}")
        );
        assert_eq!(
            counts(&[Working, Ended]),
            format!("Codex: 1 working, 2 children{tail}")
        );
        assert_eq!(
            counts(&[Unknown, Unknown]),
            format!("Codex: 2 unknown, 2 children{tail}"),
            "no zero working beside unknown children"
        );
        assert_eq!(
            counts(&[Working, WaitingInput, Unknown, TurnComplete]),
            format!("Codex: 1 working, 1 waiting for input, 1 unknown, 4 children{tail}")
        );
        assert_eq!(
            counts(&[WaitingInput, Ended]),
            format!("Codex: 1 waiting for input, 2 children{tail}"),
            "a waiting child is not hidden inside a working count"
        );
    }

    #[test]
    fn busy_badges_explain_themselves() {
        assert_eq!(busy_tooltip("deleting"), "Deleting this worktree\u{2026}");
    }

    #[test]
    fn pr_colors_follow_lifecycle_in_both_themes_for_every_check_state() {
        for (bg, colors) in [
            (0xffffff, [0x1a7f37, 0x8250df, 0xd1242f]),
            (0x1e1e2e, [0x3fb950, 0xab7df8, 0xf85149]),
        ] {
            for (state, color) in [PrState::Open, PrState::Merged, PrState::Closed]
                .into_iter()
                .zip(colors)
            {
                for checks in [
                    CheckState::Success,
                    CheckState::Failure,
                    CheckState::Pending,
                    CheckState::None,
                ] {
                    let info = pr(state, checks, "https://github.com/org/repo/pull/1");
                    assert_eq!(
                        pr_badge(&info, gpui::rgb(bg).into()).1,
                        gpui::rgb(color).into(),
                        "{state:?}, {checks:?}"
                    );
                    assert!(pr_tooltip(&info).contains(match state {
                        PrState::Open => "open",
                        PrState::Merged => "merged",
                        PrState::Closed => "closed",
                    }));
                }
            }
        }
    }

    #[test]
    fn sidebar_marks_keep_their_hue_and_contrast_on_every_row_surface() {
        for (background, foreground) in [
            (0xffffff, 0x1f2328),
            (0xeff1f5, 0x4c4f69),
            (0x0d1117, 0xe6edf3),
            (0x1e1e2e, 0xcdd6f4),
        ] {
            let fg: Hsla = gpui::rgb(foreground).into();
            let bg = blend(gpui::rgb(background).into(), fg, 0.04);
            let waiting = waiting_tint(fg, bg);
            let surfaces = [
                bg,
                blend(bg, fg, SELECTED_ROW),
                blend(bg, waiting.opacity(1.0), waiting.a),
                blend(bg, fg, 0.08),
            ];
            for base in [
                gpui::rgb(0xf9e2af).into(),
                gpui::rgb(0xf38ba8).into(),
                gpui::rgb(0xa6e3a1).into(),
                fg,
            ] {
                for minimum in [3.0, 4.5] {
                    let color = sidebar_mark_color(base, fg, bg, minimum);
                    assert!((color.h - base.h).abs() < 1e-3 && (color.s - base.s).abs() < 1e-3);
                    for surface in surfaces {
                        assert!(
                            ratio(luminance(color), luminance(surface)) >= minimum,
                            "{background:x}: {base:?} below {minimum}:1"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn agent_badges_stand_out_three_to_one_in_light_and_dark_themes() {
        let contrast = |a: Hsla, b: Hsla| ratio(luminance(a), luminance(b));
        for (bg, fg) in [
            (0xffffff, 0x1f2328),
            (0xeff1f5, 0x4c4f69),
            (0x0d1117, 0xe6edf3),
            (0x1e1e2e, 0xcdd6f4),
        ] {
            let (bg, fg): (Hsla, Hsla) = (gpui::rgb(bg).into(), gpui::rgb(fg).into());
            let sidebar = blend(bg, fg, 0.04);
            let selected = blend(sidebar, fg, SELECTED_ROW);
            for base in AGENT_COLORS {
                let color = fit_color(gpui::rgb(base).into(), &[sidebar, selected], 3.0);
                for surface in [sidebar, selected] {
                    assert!(
                        contrast(color, surface) >= 3.0 - 1e-3,
                        "{base:06x} on {surface:?}: {}",
                        contrast(color, surface)
                    );
                }
            }
        }
    }

    #[test]
    fn identicons_stand_out_three_to_one_in_light_and_dark_themes() {
        let contrast = |a: Hsla, b: Hsla| ratio(luminance(a), luminance(b));
        let themes = [
            ("GitHub Light Default", 0xffffff, 0x1f2328),
            ("Catppuccin Latte", 0xeff1f5, 0x4c4f69),
            ("GitHub Dark Default", 0x0d1117, 0xe6edf3),
            ("Catppuccin Mocha", 0x1e1e2e, 0xcdd6f4),
        ];
        for (theme, bg, fg) in themes {
            let (bg, fg): (Hsla, Hsla) = (gpui::rgb(bg).into(), gpui::rgb(fg).into());
            let sidebar = blend(bg, fg, 0.04);
            let waiting = waiting_tint(fg, sidebar);
            // What a picture can sit on: a plain, selected, waiting or hovered
            // row, and its own tile.
            let surfaces = [
                ("sidebar", sidebar),
                ("selected row", blend(sidebar, fg, SELECTED_ROW)),
                (
                    "waiting row",
                    blend(sidebar, waiting.opacity(1.0), waiting.a),
                ),
                ("hovered row and tile", blend(sidebar, fg, 0.08)),
            ];
            for hue in 0..360 {
                let icon = Identicon {
                    cells: [[true; 5]; 5],
                    hue,
                };
                let color = identicon_color(&icon, fg, sidebar);
                for (name, surface) in surfaces {
                    let found = contrast(color, surface);
                    assert!(
                        found >= 3.0,
                        "{theme} hue {hue} on the {name}: {found:.2}:1"
                    );
                }
            }
        }
    }

    #[test]
    fn status_icons_stand_out_three_to_one_in_light_and_dark_themes() {
        let contrast = |a: Hsla, b: Hsla| ratio(luminance(a), luminance(b));
        // Terminal background and text of each theme.
        let themes = [
            ("GitHub Light Default", 0xffffff, 0x1f2328),
            ("Catppuccin Latte", 0xeff1f5, 0x4c4f69),
            ("GitHub Dark Default", 0x0d1117, 0xe6edf3),
            ("Catppuccin Mocha", 0x1e1e2e, 0xcdd6f4),
        ];
        let statuses = [
            None,
            Some(AgentStatus::Working),
            Some(AgentStatus::WaitingInput),
            Some(AgentStatus::Review),
            Some(AgentStatus::Idle),
        ];
        let hex = |c: Hsla| {
            let c = c.to_rgb();
            let byte = |v: f32| (v * 255.0).round() as u8;
            format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
        };
        let mut low = Vec::new();
        for (theme, bg, fg) in themes {
            let (bg, fg): (Hsla, Hsla) = (gpui::rgb(bg).into(), gpui::rgb(fg).into());
            // The sidebar is the background blended 4% toward the text; the
            // tab bar 6%, with the active tab on the background itself.
            let sidebar = blend(bg, fg, 0.04);
            let bar = blend(bg, fg, 0.06);
            for status in statuses {
                let base = status_base(status);
                for (icon, color) in [
                    ("sidebar", status_color(status, fg, sidebar)),
                    ("tab", status_color(status, fg, bar)),
                ] {
                    assert!(
                        (color.h - base.h).abs() < 1e-3 && (color.s - base.s).abs() < 1e-3,
                        "{theme} {icon} {status:?} left its hue"
                    );
                }
                let color = status_color(status, fg, sidebar);
                let selected = blend(sidebar, fg, SELECTED_ROW);
                if contrast(base, sidebar).min(contrast(base, selected)) >= 3.0 {
                    assert_eq!(color, base, "{theme} {status:?} changed while legible");
                }
                let mut under = vec![
                    ("sidebar", color, sidebar),
                    ("selected row", color, selected),
                    ("tab bar", status_color(status, fg, bar), bar),
                    ("active tab", status_color(status, fg, bar), bg),
                ];
                if status == Some(AgentStatus::WaitingInput) {
                    let tint = waiting_tint(fg, sidebar);
                    let tinted = blend(sidebar, tint.opacity(1.0), tint.a);
                    under.push(("tinted row", color, tinted));
                }
                for (surface, color, under) in under {
                    let ratio = contrast(color, under);
                    if ratio < 3.0 {
                        low.push(format!(
                            "{theme}, {surface} {}: {status:?} {} {ratio:.2}:1",
                            hex(under),
                            hex(color)
                        ));
                    }
                }
            }
        }
        assert!(
            low.is_empty(),
            "below 3:1 (WCAG 2.2 SC 1.4.11):\n{}",
            low.join("\n")
        );
    }

    fn pr(state: PrState, checks: CheckState, url: &str) -> PrInfo {
        PrInfo {
            number: 5,
            url: url.into(),
            state,
            checks,
        }
    }

    #[test]
    fn pr_tooltips_name_the_state_and_the_repository() {
        let url = "https://github.example.com/org/repo/pull/5";
        let cases = [
            (
                PrState::Merged,
                CheckState::Success,
                "PR #5 merged. Click to open.",
            ),
            (
                PrState::Closed,
                CheckState::None,
                "PR #5 closed without merging. Click to open.",
            ),
            (
                PrState::Open,
                CheckState::Success,
                "PR #5 open, checks passed. Click to open.",
            ),
            (
                PrState::Open,
                CheckState::Failure,
                "PR #5 open, checks failed. Click to open.",
            ),
            (
                PrState::Open,
                CheckState::Pending,
                "PR #5 open, checks running. Click to open.",
            ),
            (
                PrState::Open,
                CheckState::None,
                "PR #5 open, no checks. Click to open.",
            ),
        ];
        for (state, checks, first) in cases {
            assert_eq!(
                pr_tooltip(&pr(state, checks, url)),
                format!("{first}\ngithub.example.com/org/repo#5")
            );
        }
        assert_eq!(
            pr_tooltip(&pr(PrState::Open, CheckState::None, "not a url")),
            "PR #5 open, no checks. Click to open."
        );
        assert_eq!(
            pr_tooltip(&pr(
                PrState::Merged,
                CheckState::None,
                "https://gitlab.com/group/proj/-/merge_requests/5"
            )),
            "MR !5 merged. Click to open.\ngitlab.com/group/proj!5"
        );
    }

    #[test]
    fn pr_location_reads_github_gitlab_and_gitea_urls() {
        assert_eq!(
            pr_location("https://github.com/magicsih/chda/pull/49").as_deref(),
            Some("github.com/magicsih/chda")
        );
        assert_eq!(
            pr_location("https://gitlab.com/group/sub/proj/-/merge_requests/12").as_deref(),
            Some("gitlab.com/group/sub/proj")
        );
        assert_eq!(
            pr_location("https://gitea.example.com/org/repo/pulls/3").as_deref(),
            Some("gitea.example.com/org/repo")
        );
        assert_eq!(pr_location("https://github.com/pull/x"), None);
    }

    #[test]
    fn git_badge_tooltips_count_correctly() {
        let b = GitBadges {
            changed: 2,
            untracked: 1,
            conflicted: 2,
            ..Default::default()
        };
        assert_eq!(
            dirty_tooltip(&b),
            "3 changed files (uncommitted or untracked)."
        );
        assert_eq!(conflicts_tooltip(2), "2 files with merge conflicts.");
        assert_eq!(conflicts_tooltip(1), "1 file with merge conflicts.");
        assert_eq!(plural(1, "commit", "commits"), "1 commit");
        let diff = DiffSummary {
            base: "origin/main".into(),
            merge_base: "abc".into(),
            files: 3,
            added: 120,
            removed: 1,
        };
        assert_eq!(
            diff_tooltip(&diff),
            "3 files changed against origin/main: 120 lines added, 1 removed.\nClick to view the diff."
        );
    }

    #[test]
    fn status_tooltip_names_busy_agents_most_urgent_first() {
        let names = vec![
            AgentLabel::new(0, "claude", "CC".into(), "Claude Code"),
            AgentLabel::new(1, "codex", "CX".into(), "Codex"),
        ];
        let mut wt = WorktreeEntry::default();
        assert_eq!(status_tooltip(&wt, &names), "No agent is active here.");
        wt.agents.insert("codex".into(), AgentStatus::Working);
        wt.agents.insert("claude".into(), AgentStatus::WaitingInput);
        assert_eq!(
            status_tooltip(&wt, &names),
            "Claude Code is waiting for input.\nCodex is working.\nClick to go there."
        );
    }

    #[test]
    fn child_ring_status_prioritizes_waiting_over_working_and_ignores_settled() {
        use chda_core::agents::{ChildActivity, ChildEvent, ChildState};
        let child = |id: &str, state| ChildActivity {
            agent: "claude".into(),
            parent: "p1".into(),
            child: ChildEvent {
                id: id.into(),
                label: None,
                state,
                started: state == ChildState::Working,
            },
            observed_at: 10,
        };
        let working = ChildCounts::of(&[child("c1", ChildState::Working)]);
        assert_eq!(working.ring_status(), Some(AgentStatus::Working));
        assert_eq!(
            working.describe_active("Claude Code").as_deref(),
            Some("Claude Code: 1 child working.")
        );

        let mixed = ChildCounts::of(&[
            child("c1", ChildState::Working),
            child("c2", ChildState::WaitingInput),
            child("c3", ChildState::Unknown),
        ]);
        assert_eq!(mixed.ring_status(), Some(AgentStatus::WaitingInput));
        assert_eq!(
            mixed.describe_active("Claude Code").as_deref(),
            Some("Claude Code: 1 child waiting for input, 1 child working.")
        );

        let settled = ChildCounts::of(&[
            child("c1", ChildState::TurnComplete),
            child("c2", ChildState::Ended),
            child("c3", ChildState::Unknown),
        ]);
        assert_eq!(settled.ring_status(), None);
        assert_eq!(settled.describe_active("Claude Code"), None);
    }
}
