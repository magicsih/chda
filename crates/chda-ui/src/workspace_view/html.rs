//! Explicitly open a local HTML attachment from the focused conversation.
use super::*;
use chda_core::agents::{ReplyRevision, last_reply};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    pane: PaneId,
    conversation: AgentSessionRef,
    cwd: Option<PathBuf>,
    since: u64,
    request: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attachment {
    source: Arc<Source>,
    revision: Arc<ReplyRevision>,
    path: PathBuf,
    identity: Option<platform::HtmlFile>,
}

fn destination(raw: &str, home: &Path, cwd: Option<&Path>, markdown: bool) -> Option<PathBuf> {
    let text = raw.trim();
    if text.is_empty()
        || text.starts_with("//")
        || text.contains(['\\', '#', '?'])
        || text.chars().any(char::is_control)
    {
        return None;
    }
    let path = if text.starts_with("file://") {
        let url = url::Url::parse(text).ok()?;
        if url.host_str().is_some() || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        url.to_file_path().ok()?
    } else {
        if text.contains(':') {
            return None;
        }
        let decoded = if markdown {
            percent_encoding::percent_decode_str(text)
                .decode_utf8()
                .ok()?
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        if decoded.starts_with("//")
            || decoded.starts_with("~//")
            || decoded.contains(['\\', ':'])
            || decoded.chars().any(char::is_control)
        {
            return None;
        }
        let p = Path::new(decoded.as_ref());
        if let Some(rel) = decoded.strip_prefix("~/") {
            home.join(rel)
        } else if p.is_absolute() {
            p.to_owned()
        } else {
            cwd?.join(p)
        }
    };
    let name = path.to_str()?;
    if name.starts_with("//") || name.contains(['…', '\\']) || name.chars().any(char::is_control)
    {
        return None;
    }
    let ext = path.extension()?.to_str()?;
    (path.is_absolute() && (ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")))
        .then_some(path)
}

fn references(text: &str, home: &Path, cwd: Option<&Path>) -> Vec<(String, PathBuf)> {
    static PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"(?i)(?:^|[\s(,;])(?:"([^"\n]+\.html?)"|'([^'\n]+\.html?)'|((?:file:///|/|~/|\.\.?/|[\w.-]+/)[^\s<>"']*?\.html?))"#,
    ).unwrap()
    });
    let mut out = Vec::new();
    let mut link = None;
    let mut title = String::new();
    let mut in_code = false;
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => in_code = true,
            Event::End(TagEnd::CodeBlock | TagEnd::Image) => in_code = false,
            _ if in_code => continue,
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = Some(dest_url);
                title.clear();
            }
            Event::End(TagEnd::Link) => {
                if let Some(url) = link.take()
                    && let Some(path) = destination(&url, home, cwd, true)
                {
                    out.push((std::mem::take(&mut title), path));
                }
            }
            Event::Text(s) | Event::Code(s) if link.is_some() => title.push_str(&s),
            Event::Code(s) => {
                if let Some(path) = destination(&s, home, cwd, false) {
                    out.push((String::new(), path));
                }
            }
            Event::Text(s) => {
                for cap in PATH.captures_iter(&s) {
                    // Leave the boundary unconsumed so adjacent paths stay separate.
                    let tail = &s[cap.get(0).unwrap().end()..];
                    let tail = tail.strip_prefix('.').unwrap_or(tail);
                    if !tail.is_empty()
                        && !tail.starts_with([')', ',', ';'])
                        && !tail.starts_with(char::is_whitespace)
                    {
                        continue;
                    }
                    if let Some(token) = cap.iter().skip(1).flatten().next()
                        && let Some(path) = destination(token.as_str(), home, cwd, false)
                    {
                        out.push((String::new(), path));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

impl WorkspaceView {
    fn html_source(&self) -> Option<Source> {
        let pane = self.ws.focused_pane()?;
        let info = self.ws.pane(pane)?;
        let agent = info.agent.as_ref()?;
        let conversation = info.agent_session.clone()?;
        if !info.agent_live
            || agent.agent != conversation.agent
            || !matches!(agent.status, AgentStatus::Idle | AgentStatus::Review)
        {
            return None;
        }
        Some(Source {
            pane,
            conversation,
            cwd: info.cwd.clone(),
            since: agent.since,
            request: self.html_request,
        })
    }

    pub(super) fn open_reply_html(
        &mut self,
        _: &OpenReplyHtml,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.quick_action_available() {
            return;
        }
        self.html_request = self.html_request.wrapping_add(1);
        self.restore_focus(window, cx);
        let Some(source) = self.html_source() else {
            self.notify_error(
                "Select a Claude Code or Codex terminal with a completed reply.".into(),
            );
            cx.notify();
            return;
        };
        let Some(adapter) = self.adapters.iter().find(|a| {
            a.id().as_str() == source.conversation.agent
                && matches!(a.id(), AgentId::Claude | AgentId::Codex)
        }) else {
            self.notify_error("HTML replies are available for Claude Code and Codex.".into());
            cx.notify();
            return;
        };
        let roots = adapter.session_roots();
        let agent = adapter.id();
        let id = SessionId(source.conversation.session.clone());
        let home = self.env.home();
        let worktree = source
            .cwd
            .as_deref()
            .and_then(|cwd| self.sidebar.read(cx).model.worktree_for_path(cwd))
            .map(|(_, wt)| wt.path.clone());
        let operation = self.env.windows.borrow().update.operation();
        let task = cx.background_spawn(async move {
            let reply = last_reply(agent, &id, &roots)
                .ok_or("Could not verify the latest completed reply in this conversation.")?;
            let paths = references(&reply.text, &home, reply.cwd.as_deref());
            if paths.is_empty() {
                return Err("No local HTML file in the last reply.");
            }
            let mut seen = HashSet::new();
            let mut files = Vec::new();
            let revision = Arc::new(reply.revision);
            let roots = [Some(home.join("Pages")), worktree]
                .into_iter()
                .flatten()
                .filter_map(|p| p.canonicalize().ok())
                .collect::<Vec<_>>();
            for (title, path) in paths {
                if files.len() >= 100 {
                    return Err("Too many HTML links in the last reply.");
                }
                let identity = platform::HtmlFile::inspect(&path);
                let real = identity.as_ref().map(|i| i.path.clone());
                if !seen.insert(real.clone().unwrap_or_else(|| path.clone())) {
                    continue;
                }
                let direct = real.is_some_and(|p| roots.iter().any(|r| p.starts_with(r)));
                files.push((title, path, identity, direct));
            }
            Ok((revision, files))
        });
        let source = Arc::new(source);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |v, window, cx| {
                if v.html_source().as_ref() != Some(&source)
                    || !v.quick_action_available()
                    || !window.is_window_active()
                {
                    return;
                }
                cx.notify();
                let (revision, files) = match result {
                    Ok(r) => r,
                    Err(message) => {
                        v.notify_error(message.into());
                        return;
                    }
                };
                let single = files.len() == 1;
                let mut items = Vec::new();
                for (title, path, identity, direct) in files {
                    let target = Attachment {
                        source: source.clone(),
                        revision: revision.clone(),
                        path,
                        identity,
                    };
                    if single && (direct || target.identity.is_none()) {
                        v.open_attachment(target, window, cx);
                        return;
                    }
                    let name = target
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let label = if target.identity.is_none() {
                        format!("{name} (unavailable)")
                    } else if title.trim().is_empty() {
                        name.into_owned()
                    } else {
                        title.chars().take(48).collect()
                    };
                    let detail = target
                        .identity
                        .as_ref()
                        .map_or(&target.path, |f| &f.path)
                        .display()
                        .to_string();
                    items.push(PaletteItem {
                        label,
                        detail,
                        command: PaletteCommand::OpenAttachment(target),
                    });
                }
                v.open_palette(
                    items,
                    0,
                    if single {
                        "Confirm HTML outside the worktree or ~/Pages"
                    } else {
                        "Choose HTML to open in browser"
                    },
                    window,
                    cx,
                );
            });
            drop(operation);
        })
        .detach();
    }

    pub(super) fn open_attachment(
        &mut self,
        file: Attachment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_focus(window, cx);
        let error = if self.html_source().as_ref() != Some(&file.source) || !file.revision.current()
        {
            "The conversation changed. Check the last reply again."
        } else if let Some(identity) = file.identity {
            if platform::HtmlFile::inspect(&file.path).as_ref() != Some(&identity) {
                "The HTML file changed. Check the last reply again."
            } else if self.env.system.open_html(&identity).is_err() {
                "Could not open this HTML file in the browser."
            } else {
                return;
            }
        } else {
            "HTML file not found or not a regular, non-executable file."
        };
        self.notify_error(error.into());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_use_the_destination_and_only_local_html() {
        let root = std::env::temp_dir();
        let path = root.join("메모 1.html");
        let encoded = url::Url::from_file_path(&path).unwrap();
        assert_eq!(
            references(&format!("[doc]({encoded})"), &root, None),
            [("doc".into(), path)]
        );
        let items = references(
            "[first](<./메모 (1).html>) and [second](./other%20doc.HTM)\n\n[web](https://example.org/x.html) [code](./s.html#L1) [foreign](file://host/share/a.html)\n\n```html\n./code.html\n```\n\n~/Pages/page.html\n",
            &root,
            Some(&root),
        );
        assert_eq!(
            items,
            vec![
                ("first".into(), root.join("메모 (1).html")),
                ("second".into(), root.join("other doc.HTM")),
                ("".into(), root.join("Pages/page.html"))
            ]
        );
        assert!(references("./relative.html", &root, None).is_empty());
        let adjacent = references(
            "./one.html ./two.htm, ./partial.html.txt ./bad.htm:42 ./…/cut.html",
            &root,
            Some(&root),
        );
        assert_eq!(
            adjacent,
            vec![
                ("".into(), root.join("one.html")),
                ("".into(), root.join("two.htm"))
            ]
        );
    }
}
