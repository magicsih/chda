//! Command palette: fuzzy-filtered actions, worktrees, sessions and themes.

use std::{ops::Range, path::PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    ListSizingBehavior, Pixels, Render, ScrollStrategy, Size, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::text_input::{TextInput, TextInputEvent};

/// What a palette entry does when chosen.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteCommand {
    /// A keyboard action by name, dispatched by the workspace.
    Action(&'static str),
    GoToWorktree(PathBuf),
    OpenAttachment(crate::workspace_view::html::Attachment),
    RunAgent(PathBuf, String),
    /// Run the `agent-presets` entry with this name.
    RunPreset(PathBuf, String),
    ResumeSession {
        worktree: PathBuf,
        agent: String,
        session: String,
    },
    NewWorktree(PathBuf),
    /// Check out an existing branch as a new worktree of the repository.
    CheckoutBranch(PathBuf, String),
    /// chda's theme; `None` follows the Ghostty config.
    SetTheme(Option<String>),
    /// The theme for one appearance, keeping the other's.
    SetThemeFor(chda_config::Appearance, String),
    /// Move a running pane to another tab or window.
    MovePane(chda_core::PaneId, crate::workspace_view::PaneDestination),
    /// Run a `[[commands]]` entry for the focused worktree.
    RunCommand(String),
    /// Render a Markdown file and open it in the browser.
    PreviewMarkdown(PathBuf),
    /// Open the focused worktree in the app with this `FolderApp` id.
    OpenFolderIn(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteItem {
    pub label: String,
    pub detail: String,
    pub command: PaletteCommand,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaletteEvent {
    /// The selection moved to this entry.
    Highlighted(PaletteCommand),
    Chosen(PaletteCommand),
    Dismissed,
}

const ROW_HEIGHT: f32 = 32.0;
const MAX_VISIBLE_ROWS: usize = 12;

pub struct Palette {
    items: Vec<PaletteItem>,
    input: Entity<TextInput>,
    _sub: Subscription,
    selected: usize,
    scroll: UniformListScrollHandle,
    viewport: Size<Pixels>,
    /// Text the matches were last filtered by.
    query: String,
    fg: Hsla,
    bg: Hsla,
}

impl EventEmitter<PaletteEvent> for Palette {}

/// Subsequence match with a score: lower is better; `None` means no match.
pub fn fuzzy_score(query: &str, text: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0u32;
    let mut pos = 0usize;
    let mut last = None;
    for q in query.to_lowercase().chars() {
        let found = text[pos..].iter().position(|c| *c == q)? + pos;
        if let Some(l) = last {
            score += (found - l - 1) as u32;
        } else {
            score += found as u32;
        }
        last = Some(found);
        pos = found + 1;
    }
    Some(score)
}

impl Palette {
    /// `selected` is the entry selected before anything is typed.
    pub fn new(
        items: Vec<PaletteItem>,
        selected: usize,
        placeholder: &str,
        fg: Hsla,
        bg: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(placeholder, fg, bg, cx));
        let sub = cx.subscribe(&input, |this, _, event, cx| match event {
            TextInputEvent::Submit(_) => this.choose(cx),
            TextInputEvent::Cancel => cx.emit(PaletteEvent::Dismissed),
        });
        cx.observe(&input, |this, input, cx| {
            let query = input.read(cx).text();
            if query != this.query {
                this.query = query.to_owned();
                this.select(0, cx);
            }
        })
        .detach();
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        let selected = selected.min(items.len().saturating_sub(1));
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(selected, ScrollStrategy::Center);
        Self {
            items,
            input,
            _sub: sub,
            selected,
            scroll,
            viewport: window.viewport_size(),
            query: String::new(),
            fg,
            bg,
        }
    }

    fn matches(&self) -> Vec<(u32, &PaletteItem)> {
        let mut out: Vec<(u32, &PaletteItem)> = self
            .items
            .iter()
            .filter_map(|i| {
                fuzzy_score(&self.query, &format!("{} {}", i.label, i.detail)).map(|s| (s, i))
            })
            .collect();
        out.sort_by_key(|(s, _)| *s);
        out
    }

    /// Select the `index`th match, scroll it into view and announce it.
    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        if let Some((_, item)) = self.matches().get(index) {
            let command = item.command.clone();
            cx.emit(PaletteEvent::Highlighted(command));
        }
        cx.notify();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let matches = self.matches();
        if let Some((_, item)) = matches.get(self.selected) {
            let command = item.command.clone();
            cx.emit(PaletteEvent::Chosen(command));
        }
    }

    pub fn move_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let n = self.matches().len();
        if n == 0 {
            return;
        }
        let index = (self.selected as i32 + delta).rem_euclid(n as i32) as usize;
        self.select(index, cx);
    }

    pub fn input_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
    fn rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let fg = self.fg;
        self.matches()
            .into_iter()
            .enumerate()
            .skip(range.start)
            .take(range.len())
            .map(|(i, (_, item))| {
                let selected = i == self.selected;
                div()
                    .id(("palette-item", i))
                    .when(
                        matches!(item.command, PaletteCommand::OpenAttachment(_)),
                        |d| d.tooltip(crate::tooltip::text(item.detail.clone())),
                    )
                    .flex()
                    .flex_row()
                    .h(px(ROW_HEIGHT))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(fg.opacity(0.15))
                            .debug_selector(|| "palette-selected".into())
                    })
                    .hover(|s| s.bg(fg.opacity(0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = i;
                        this.choose(cx);
                    }))
                    .child(div().flex_shrink_0().child(item.label.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(fg.opacity(0.5))
                            .child(item.detail.clone()),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input_focus(cx)
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.viewport != window.viewport_size() {
            self.viewport = window.viewport_size();
            self.scroll
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
        let fg = self.fg;
        let items = self.matches();
        let path = items.get(self.selected).and_then(|(_, item)| {
            matches!(item.command, PaletteCommand::OpenAttachment(_)).then(|| item.detail.clone())
        });
        div()
            .id("command-palette")
            .debug_selector(|| "command-palette".into())
            .w(px(560.0))
            .max_w_full()
            .max_h_full()
            .min_h_0()
            .overflow_hidden()
            .p_2()
            .rounded_md()
            .bg(self.bg)
            .border_1()
            .border_color(fg.opacity(0.2))
            .shadow_lg()
            .text_sm()
            .line_height(px(20.0))
            .text_color(fg)
            .flex()
            .flex_col()
            .gap_1()
            .key_context("Palette")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "down" => this.move_selection(1, cx),
                    "up" => this.move_selection(-1, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div().flex_shrink_0().child(self.input.clone()))
            .child(
                uniform_list(
                    "palette-rows",
                    items.len(),
                    cx.processor(|this, range, _, cx| this.rows(range, cx)),
                )
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .w_full()
                .min_h_0()
                .max_h(px(ROW_HEIGHT * MAX_VISIBLE_ROWS as f32))
                .track_scroll(&self.scroll),
            )
            .when_some(path, |d, path| {
                d.child(div().px_2().text_xs().flex_none().child(path))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_prefers_tight_matches() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
        assert_eq!(fuzzy_score("nt", "New Tab"), Some(3));
        assert!(
            fuzzy_score("spl", "Split right").unwrap()
                < fuzzy_score("spl", "Some pale line").unwrap()
        );
        assert_eq!(fuzzy_score("zz", "New Tab"), None);
    }
}
