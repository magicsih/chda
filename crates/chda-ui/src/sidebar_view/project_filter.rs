//! A per-window projection over the existing Projects tree. The cursor stores
//! a path so a refresh cannot silently reassign Enter to a different branch.
use super::*;
use crate::text_input::{TextInput, TextInputEvent};
use unicode_normalization::UnicodeNormalization;

#[derive(Default)]
pub(super) struct ProjectFilter {
    query: String,
    pub(super) cursor: Option<PathBuf>,
    scroll: Option<Point<Pixels>>,
    pub(super) temporary: bool,
}

fn normalize(s: &str) -> String {
    s.trim().nfc().flat_map(char::to_lowercase).collect()
}

impl ProjectFilter {
    pub(super) fn active(&self) -> bool {
        !self.query.is_empty()
    }
    fn project(&self, repo: &RepoEntry) -> bool {
        !self.active()
            || normalize(&repo.name).contains(&self.query)
            || normalize(&repo.path.to_string_lossy()).contains(&self.query)
    }
    fn branch(&self, wt: &WorktreeEntry) -> bool {
        [wt.branch.as_deref(), wt.note.as_deref()]
            .into_iter()
            .flatten()
            .any(|text| normalize(text).contains(&self.query))
            || normalize(&wt.path.to_string_lossy()).contains(&self.query)
    }
    pub(super) fn matches(&self, repo: &RepoEntry) -> bool {
        self.project(repo) || repo.worktrees.iter().any(|w| self.branch(w))
    }
    pub(super) fn rows<'a>(
        &'a self,
        repo: &'a RepoEntry,
    ) -> impl Iterator<Item = &'a WorktreeEntry> {
        let all = self.project(repo);
        repo.worktrees.iter().filter(move |w| all || self.branch(w))
    }
}

impl SidebarView {
    pub(super) fn new_filter(
        fg: Hsla,
        bg: Hsla,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Filter projects", fg, bg, cx));
        cx.observe(&input, |s, field, cx| {
            let query = normalize(field.read(cx).text());
            if query != s.filter.query {
                if query.is_empty() {
                    s.clear_query();
                } else {
                    s.filter
                        .scroll
                        .get_or_insert_with(|| s.project_scroll.offset());
                    s.filter.query = query;
                    s.project_scroll.set_offset(Default::default());
                    s.filter.cursor = s.filtered_paths().into_iter().next();
                    s.reveal = s.filter.cursor.clone();
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&input, |s, _, event, cx| match event {
            TextInputEvent::Cancel => {
                s.finish_filter(cx);
                cx.emit(SidebarEvent::RefocusTerminal);
            }
            TextInputEvent::Submit(_) => {
                let Some(path) = s.filter.cursor.clone() else {
                    return;
                };
                if s.filtered_paths().contains(&path) {
                    s.finish_filter(cx);
                    s.select_row(Some(path.clone()), cx);
                    cx.emit(SidebarEvent::OpenWorktree(path));
                }
            }
        })
        .detach();
        input
    }

    pub(crate) fn filtering_temporarily(&self) -> bool {
        self.filter.temporary
    }
    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.temporary = true;
        window.focus(&self.filter_input.read(cx).focus_handle(cx), cx);
        cx.notify();
        // The OS delivers composition directly to the last painted input
        // handler. Install the field before the next native key event.
        window.defer(cx, |window, cx| window.draw(cx).clear(cx));
    }

    fn clear_query(&mut self) {
        if let Some(offset) = self.filter.scroll.take() {
            self.project_scroll.set_offset(offset);
        }
        self.filter.cursor = None;
        self.filter.query.clear();
        self.reveal = None;
    }

    pub(crate) fn finish_filter(&mut self, cx: &mut Context<Self>) {
        if !self.filter.temporary
            && self.filter.cursor.is_none()
            && self.filter_input.read(cx).text().is_empty()
        {
            return;
        }
        self.clear_query();
        self.filter.temporary = false;
        self.filter_input
            .update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    pub(super) fn filtered_paths(&self) -> Vec<PathBuf> {
        let groups = self
            .project_sections
            .iter()
            .filter(|s| self.filter.active() || !s.collapsed)
            .map(|s| Some(s.id.as_str()))
            .chain(
                (self.filter.active()
                    || self.project_sections.is_empty()
                    || !self.uncategorized_collapsed)
                    .then_some(None),
            );
        groups
            .flat_map(|id| self.section_repos(id))
            .filter(|(_, r)| self.filter.active() || !r.collapsed)
            .flat_map(|(_, r)| self.filter.rows(r))
            .map(|w| w.path.clone())
            .collect()
    }

    pub(super) fn filter_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .px_2()
            .py_1()
            .gap_1()
            .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                let delta = match e.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    _ => return,
                };
                cx.stop_propagation();
                let paths = s.filtered_paths();
                if paths.is_empty() {
                    return;
                }
                let next = paths
                    .iter()
                    .position(|p| Some(p) == s.filter.cursor.as_ref())
                    .map(|i| (i as isize + delta).rem_euclid(paths.len() as isize) as usize)
                    .unwrap_or(if delta > 0 { 0 } else { paths.len() - 1 });
                s.filter.cursor = Some(paths[next].clone());
                s.reveal = s.filter.cursor.clone();
                cx.notify();
            }))
            .child(
                div()
                    .debug_selector(|| "project-filter".into())
                    .flex_1()
                    .min_w_0()
                    .child(self.filter_input.clone()),
            )
            .when(!self.filter_input.read(cx).text().is_empty(), |d| {
                d.child(
                    div()
                        .id("clear-project-filter")
                        .debug_selector(|| "clear-project-filter".into())
                        .px_1()
                        .cursor_pointer()
                        .tooltip(crate::tooltip::text("Clear filter"))
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.filter_input
                                .update(cx, |field, cx| field.set_text("", cx));
                            window.focus(&s.filter_input.read(cx).focus_handle(cx), cx);
                        }))
                        .child("×"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_keeps_project_structure_and_matches_composed_notes() {
        let mut projects: Vec<_> = (0..120)
            .map(|i| RepoEntry {
                name: "service".into(),
                path: format!("/root/team-{i}/service").into(),
                folder: i % 2 == 0,
                worktrees: vec![WorktreeEntry {
                    path: format!("/root/team-{i}/service").into(),
                    is_main: true,
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect();
        let target = &mut projects[119];
        target.members = Some(vec!["frontend".into(), "api".into()]);
        target.worktrees.push(WorktreeEntry {
            path: "/tasks/login".into(),
            branch: Some("feature/auth".into()),
            note: Some("로그인 수정".nfd().collect()),
            ..Default::default()
        });
        let target = &projects[119];
        for (query, n) in [
            ("  SERVICE  ", 2),
            ("team-119", 2),
            ("AUTH", 1),
            ("/tasks", 1),
            ("로그인", 1),
            ("absent", 0),
        ] {
            let filter = ProjectFilter {
                query: normalize(query),
                ..Default::default()
            };
            assert_eq!(filter.rows(target).count(), n);
            assert_eq!(
                projects.iter().filter(|p| filter.matches(p)).count(),
                if query.trim() == "SERVICE" {
                    120
                } else {
                    usize::from(n > 0)
                }
            );
        }
    }
}
