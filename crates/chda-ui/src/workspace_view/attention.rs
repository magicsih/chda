use std::cmp::Reverse;

use chda_core::{PaneInfo, PaneRun};
use gpui::{Keystroke, ScrollHandle, WeakFocusHandle};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AttentionKind {
    Waiting,
    Failed,
    Complete,
}

impl AttentionKind {
    fn from_pane(info: &PaneInfo, has_terminal: bool) -> Option<(Self, u64)> {
        if let Some(PaneRun::Stopped { observed_at, .. }) = info.pane_run {
            return Some((Self::Failed, observed_at));
        }
        let agent = info
            .agent
            .as_ref()
            .filter(|_| info.agent_live && has_terminal)?;
        let kind = match agent.status {
            AgentStatus::WaitingInput => Self::Waiting,
            AgentStatus::Review => Self::Complete,
            _ => return None,
        };
        Some((kind, agent.since))
    }

    fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for input",
            Self::Failed => "Run failed",
            Self::Complete => "Turn complete",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AttentionRow {
    pane: PaneId,
    kind: AttentionKind,
    since: u64,
    place: String,
    details: String,
}

pub(super) struct AttentionPanel {
    pub(super) focus: FocusHandle,
    origin: Option<CloseFocus>,
    previous_focus: Option<WeakFocusHandle>,
    selected: Option<PaneId>,
    selected_index: Option<usize>,
    unavailable: bool,
    scroll: ScrollHandle,
}

impl AttentionPanel {
    fn reconcile(&mut self, rows: &[AttentionRow]) {
        let index = self
            .selected
            .and_then(|id| rows.iter().position(|row| row.pane == id));
        if let Some(index) = index {
            if self.selected_index != Some(index) {
                self.scroll.scroll_to_item(index);
            }
        } else if self.selected.take().is_some() {
            self.unavailable = true;
        }
        self.selected_index = index;
    }
}

impl WorkspaceView {
    pub(super) fn refresh_attention_rows(&self, cx: &mut Context<Self>) {
        let sidebar = &self.sidebar.read(cx).model;
        let mut rows = Vec::new();
        for tab in self.ws.tabs() {
            let panes = tab.panes();
            for (index, &pane) in panes.iter().enumerate() {
                let Some(info) = self.ws.pane(pane) else {
                    continue;
                };
                let Some((kind, since)) =
                    AttentionKind::from_pane(info, self.panes.contains_key(&pane))
                else {
                    continue;
                };
                let place = info
                    .cwd
                    .as_deref()
                    .and_then(|cwd| sidebar.worktree_for_path(cwd))
                    .map(|(repo, worktree)| {
                        let alias = (self.config.active_label == chda_config::ActiveLabel::Alias)
                            .then(|| worktree.note_title())
                            .flatten();
                        let branch = alias
                            .or(worktree.branch.as_deref())
                            .unwrap_or("detached HEAD");
                        format!("{} · {branch}", repo.name)
                    })
                    .or_else(|| {
                        info.cwd.as_deref().map(|cwd| {
                            cwd.file_name()
                                .unwrap_or(cwd.as_os_str())
                                .to_string_lossy()
                                .into_owned()
                        })
                    })
                    .unwrap_or_else(|| self.ws.tab_title(tab));
                let provider = info
                    .agent
                    .as_ref()
                    .map(|agent| agent.agent.as_str())
                    .or_else(|| {
                        info.agent_launch
                            .as_ref()
                            .map(|launch| launch.agent.as_str())
                    });
                let mut details: Vec<_> =
                    provider.map(|id| self.agent_name(id)).into_iter().collect();
                if panes.len() > 1 {
                    details.push(format!("Split #{}", index + 1));
                }
                if let Some(PaneRun::Stopped {
                    code,
                    signal,
                    error,
                    ..
                }) = &info.pane_run
                {
                    let failure = if error.is_some() {
                        "Launch error".into()
                    } else if let Some(signal) = signal {
                        format!("Signal {signal}")
                    } else if let Some(code) = code {
                        format!("Exit code {code}")
                    } else {
                        "Exit status unavailable".into()
                    };
                    details.push(failure);
                }
                rows.push(AttentionRow {
                    pane,
                    kind,
                    since,
                    place,
                    details: details.join(" · "),
                });
            }
        }

        let views = {
            let mut registry = self.env.windows.borrow_mut();
            let Some(entry) = registry
                .entries
                .iter_mut()
                .find(|e| e.view == self.self_weak)
            else {
                return;
            };
            if entry.attention == rows {
                return;
            }
            entry.attention = rows;
            registry.entries.iter().map(|e| e.view.clone()).collect()
        };
        Self::invalidate_attention_views(views, cx);
    }

    pub(super) fn invalidate_attention_views(views: Vec<gpui::WeakEntity<Self>>, cx: &mut App) {
        // A move can update both owners in one call. Let both updates finish
        // before any open panel observes the new list.
        cx.defer(move |cx| {
            for view in views {
                if let Some(view) = view.upgrade()
                    && view.read(cx).attention.is_some()
                {
                    cx.notify(view.entity_id());
                }
            }
        });
    }

    fn attention_rows(&self) -> Vec<AttentionRow> {
        let registry = self.env.windows.borrow();
        let mut rows: Vec<_> = registry
            .entries
            .iter()
            .flat_map(|e| e.attention.iter().cloned())
            .collect();
        rows.sort_unstable_by_key(|row| (row.kind, Reverse(row.since), row.pane));
        rows
    }

    pub(super) fn show_attention(
        &mut self,
        _: &ShowAttention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_attention(window, cx) {
            return;
        }
        if self.palette.take().is_some() {
            self.restore_theme(cx);
            self.restore_focus(window, cx);
        }
        let previous_focus = window.focused(cx).map(|handle| handle.downgrade());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let selected = self.attention_rows().first().map(|row| row.pane);
        self.attention = Some(AttentionPanel {
            focus,
            origin: self.input_origin(),
            previous_focus,
            selected,
            selected_index: None,
            unavailable: false,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn close_attention(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.attention.take() else {
            return false;
        };
        if let Some(origin) = panel.origin
            && Some(origin) != self.input_origin()
        {
            self.restore_close_focus(origin, window, cx);
        } else if let Some(focus) = panel.previous_focus.and_then(|focus| focus.upgrade()) {
            window.focus(&focus, cx);
        } else {
            self.restore_focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn attention_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.attention.is_none() {
            return false;
        }
        if key.modifiers.modified() {
            return true;
        }
        let rows = self.attention_rows();
        let panel = self.attention.as_mut().unwrap();
        panel.reconcile(&rows);
        match key.key.as_str() {
            "enter" => {
                if let Some(pane) = panel.selected {
                    self.open_attention_pane(pane, window, cx);
                }
            }
            "escape" => {
                self.close_attention(window, cx);
            }
            "up" | "down" if !rows.is_empty() => {
                let index = match (key.key.as_str(), panel.selected_index) {
                    ("up", Some(index)) => (index + rows.len() - 1) % rows.len(),
                    ("up", None) => rows.len() - 1,
                    (_, Some(index)) => (index + 1) % rows.len(),
                    (_, None) => 0,
                };
                panel.selected = Some(rows[index].pane);
                panel.unavailable = false;
                panel.reconcile(&rows);
                cx.notify();
            }
            _ => {}
        }
        true
    }

    fn open_attention_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let opened = if self.ws.pane(pane).is_some() {
            self.focus_attention_pane(pane, window, cx)
        } else {
            let owner = self
                .env
                .windows
                .borrow()
                .entries
                .iter()
                .find(|entry| {
                    entry.view != self.self_weak
                        && entry.attention.iter().any(|row| row.pane == pane)
                })
                .map(|entry| (entry.window, entry.view.clone()));
            owner.is_some_and(|(handle, owner)| {
                handle
                    .update(cx, |_, target_window, cx| {
                        owner
                            .update(cx, |view, cx| {
                                view.focus_attention_pane(pane, target_window, cx)
                            })
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
            })
        };
        if opened {
            self.close_attention(window, cx);
        } else if let Some(panel) = self.attention.as_mut() {
            panel.selected = None;
            panel.selected_index = None;
            panel.unavailable = true;
            cx.notify();
        }
    }

    fn focus_attention_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((kind, _)) = self
            .ws
            .pane(pane)
            .and_then(|info| AttentionKind::from_pane(info, self.panes.contains_key(&pane)))
        else {
            return false;
        };
        if !self.ws.focus_pane(pane) {
            return false;
        }
        self.attention = None;
        self.palette = None;
        self.restore_theme(cx);
        if self
            .ws
            .active_tab()
            .and_then(|tab| tab.terminal())
            .and_then(|tab| tab.zoomed)
            .is_some_and(|zoomed| zoomed != pane)
        {
            self.ws.toggle_zoom();
        }
        cx.activate(true);
        if !window.is_window_active() {
            platform::activate_window(window);
        }
        if kind == AttentionKind::Failed {
            self.load_previous_run(pane, cx);
            if self.previous_runs.contains_key(&pane) {
                self.previous_open.insert(pane);
            }
        } else if let Some((terminal, _)) = self.panes.get(&pane) {
            self.previous_open.remove(&pane);
            terminal.read(cx).jump_to_last_prompt();
        }
        self.focus_active(window, cx);
        true
    }

    pub(super) fn render_attention(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.attention.as_ref()?;
        let rows = self.attention_rows();
        let panel = self.attention.as_mut().unwrap();
        panel.reconcile(&rows);
        let selected = panel.selected;
        let fg = hsla(self.settings.colors.foreground.unwrap_or_default());
        let bg = hsla(self.settings.colors.background.unwrap_or_default());
        let count = rows.len();
        let now = now_ms();
        let list = div()
            .id("attention-rows")
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .max_h(px(360.))
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .children(rows.into_iter().map(|row| {
                let pane = row.pane;
                let mut details = row.details;
                if row.since != 0 {
                    if !details.is_empty() {
                        details.push_str(" · ");
                    }
                    details.push_str(&chda_core::relative_age(now, row.since));
                }
                div()
                    .id(("attention-pane", pane.raw()))
                    .debug_selector(move || format!("attention-pane-{}", pane.raw()))
                    .flex_shrink_0()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(fg.opacity(0.12))
                    .when(selected == Some(pane), |row| {
                        row.bg(blend(bg, fg, 0.12)).border_color(fg.opacity(0.5))
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(blend(bg, fg, 0.16)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_attention_pane(pane, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(row.kind.label()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(row.place),
                            ),
                    )
                    .when(!details.is_empty(), |row| {
                        row.child(div().text_xs().text_color(fg.opacity(0.72)).child(details))
                    })
            }));
        let card = div()
            .id("attention-panel")
            .debug_selector(|| "attention-panel".into())
            .track_focus(&panel.focus)
            .w(px(560.))
            .max_w_full()
            .max_h_full()
            .min_h_0()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .bg(blend(bg, fg, 0.07))
            .border_1()
            .border_color(fg.opacity(0.28))
            .shadow_lg()
            .text_sm()
            .text_color(fg)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Needs attention"),
                    )
                    .when(count > 0, |d| {
                        d.child(div().text_xs().child(if count == 1 {
                            "1 item".into()
                        } else {
                            format!("{count} items")
                        }))
                    }),
            )
            .when(count == 0, |d| {
                d.child(
                    div()
                        .id("attention-empty")
                        .debug_selector(|| "attention-empty".into())
                        .py_3()
                        .child("No sessions need attention."),
                )
            })
            .when(count > 0, |d| d.child(list))
            .when(panel.unavailable, |d| {
                d.child(
                    div()
                        .id("attention-unavailable")
                        .debug_selector(|| "attention-unavailable".into())
                        .child("This session no longer needs attention."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .text_xs()
                    .text_color(fg.opacity(0.72))
                    .when(count > 0, |d| {
                        d.child("↑ ↓ Select").child("Enter Open terminal")
                    })
                    .child("Esc Close"),
            );
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .pt_12()
                    .pb_3()
                    .px_3()
                    .flex()
                    .items_start()
                    .justify_center()
                    .occlude()
                    .child(card),
            )
            .into_any_element(),
        )
    }
}
