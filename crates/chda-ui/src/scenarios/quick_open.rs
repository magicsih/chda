use super::{harness::Harness, sidebar::draw_sidebar_frame};
use chda_config::ChdaConfig;
use chda_core::agents::HookKind;
use gpui::TestAppContext;

#[gpui::test]
fn project_filter_narrows_in_place_and_escape_preserves_input(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "filter-in-place", |home| {
        ChdaConfig {
            repos: vec![home.repo("atlas"), home.repo("orbit")],
            ..Default::default()
        }
        .save(&home.config)
        .unwrap();
    });
    h.wait_prompt();
    h.wait_for("worktrees", |v, cx| {
        v.sidebar
            .read(cx)
            .model
            .repos
            .iter()
            .all(|r| !r.worktrees.is_empty())
    });
    let pane = h.read(|v, _| v.ws.focused_pane());
    h.type_text("echo before-");
    h.keys("cmd-p");
    h.type_text("ORBIT");
    draw_sidebar_frame(&mut h);
    assert!(h.cx.debug_bounds("repo-0").is_none());
    assert!(h.cx.debug_bounds("repo-1").is_some());
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), pane);
    h.keys("escape");
    draw_sidebar_frame(&mut h);
    assert!(h.cx.debug_bounds("repo-0").is_some());
    h.type_text("after");
    h.keys("enter");
    h.wait_for("original input", |v, cx| {
        v.focused_text(cx)
            .lines()
            .any(|line| line.trim() == "before-after")
    });
}

#[gpui::test]
fn open_html_from_the_exact_last_reply(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "reply-html", |home| {
        std::fs::create_dir_all(&home.claude_projects).unwrap();
        std::fs::create_dir_all(home.home.join("Pages")).unwrap();
        let file = home.home.join("Pages/report.html");
        std::fs::write(&file, "<p>test</p>").unwrap();
        let row = serde_json::json!({"type":"assistant","sessionId":"exact","uuid":"answer","cwd":home.home,"message":{"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":format!("[report]({})",file.display())},{"type":"text","text":"Done"}]}});
        std::fs::write(home.claude_projects.join("exact.jsonl"), format!("{row}\n")).unwrap();
    });
    h.wait_prompt();
    let pane = h.read(|v, _| v.ws.focused_pane().unwrap());
    h.hook_session(Some(pane.raw()), &h.home.home, HookKind::Stopped, "exact");
    h.wait_for("the conversation", |v, _| {
        v.ws.pane(pane)
            .unwrap()
            .agent_session
            .as_ref()
            .is_some_and(|s| s.session == "exact")
    });
    h.cx.update(|window, _| window.activate_window());
    h.keys("cmd-shift-b");
    let system = h.system.clone();
    h.wait_for("browser", |_, _| !system.0.borrow().opened_files.is_empty());
    assert_eq!(
        h.system.0.borrow().opened_files,
        [h.home.home.join("Pages/report.html")]
    );
    h.system.0.borrow_mut().browser_failure = true;
    h.keys("cmd-shift-b");
    h.wait_for("browser failed", |v, _| {
        v.notifications
            .latest()
            .is_some_and(|m| m.contains("in the browser"))
    });
    h.system.0.borrow_mut().browser_failure = false;
    let record = h.home.claude_projects.join("exact.jsonl");
    let outside = h.home.home.join("outside.html");
    std::fs::write(&outside, "external").unwrap();
    let reply = |text: &str| {
        serde_json::json!({"type":"assistant","sessionId":"exact","cwd":h.home.home,"message":{"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":text}]}}).to_string()
    };
    let one = reply("[outside](outside.html)");
    let none = reply("finished");
    std::fs::write(&record, &one).unwrap();
    h.keys("cmd-shift-b");
    h.wait_for("external confirmation", |v, _| v.palette.is_some());
    assert_eq!(h.system.0.borrow().opened_files.len(), 1);
    h.keys("enter");
    assert_eq!(h.system.0.borrow().opened_files.last(), Some(&outside));
    std::fs::write(&record, format!("{one}\n{none}")).unwrap();
    h.keys("cmd-shift-b");
    h.wait_for("no HTML", |v, _| {
        v.notifications
            .latest()
            .is_some_and(|m| m.contains("No local HTML"))
    });
    assert_eq!(h.system.0.borrow().opened_files.len(), 2);
    // Exercise the same bounded reader used on a hotkey, with no external state.
    use chda_core::agents::{AgentId, SessionId, last_reply};
    let roots = [h.home.claude_projects.clone()];
    let read = || last_reply(AgentId::Claude, &SessionId("exact".into()), &roots);
    std::fs::write(&record, format!("{one}\n{{")).unwrap();
    assert!(read().is_none());
    std::fs::write(&record, &one).unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&record)
        .unwrap();
    file.set_len(33_554_433).unwrap();
    assert!(read().is_none());
    file.set_len(one.len() as u64).unwrap();
    assert!(read().is_some());
    let duplicate = roots[0].join("other");
    std::fs::create_dir(&duplicate).unwrap();
    std::fs::write(duplicate.join("exact.jsonl"), &none).unwrap();
    assert!(read().is_none());
}

#[gpui::test]
fn temporary_filter_respects_sections_composition_and_refresh(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut h = Harness::open(cx, "filter-hidden", |home| {
        let first = home.repo("first/orbit");
        let second = home.repo("second/orbit");
        let archived = home.repo("archived/orbit");
        ChdaConfig {
            repos: vec![first.clone(), second.clone(), archived.clone()],
            archived_repos: vec![archived],
            sidebar_visible: false,
            project_collapsed: true,
            collapsed_repos: vec![first.clone()],
            repo_sections: [(first, "apps".into())].into(),
            project_sections: vec![chda_config::ProjectSection {
                id: "apps".into(),
                name: "Apps".into(),
                collapsed: true,
            }],
            ..Default::default()
        }
        .save(&home.config)
        .unwrap();
    });
    h.wait_prompt();
    h.wait_for("loaded", |v, cx| {
        v.sidebar
            .read(cx)
            .model
            .repos
            .iter()
            .take(2)
            .all(|r| !r.worktrees.is_empty())
    });
    let pane = h.read(|v, _| v.ws.focused_pane());
    h.keys("cmd-p");
    h.type_text("missing");
    h.keys("enter");
    draw_sidebar_frame(&mut h);
    assert!(h.cx.debug_bounds("repo-0").is_none());
    let clear = h.cx.debug_bounds("clear-project-filter").unwrap();
    h.cx.simulate_click(clear.center(), gpui::Modifiers::default());
    let field = h.read(|v, cx| v.sidebar.read(cx).filter_input.clone());
    h.cx.update(|window, cx| {
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(None, "orbit", Some(5..5), window, cx)
        })
    });
    h.keys("enter");
    draw_sidebar_frame(&mut h);
    assert!(h.cx.debug_bounds("repo-0").is_some());
    assert!(h.cx.debug_bounds("repo-1").is_some());
    assert!(h.cx.debug_bounds("repo-2").is_none());
    h.cx.update(|window, cx| {
        field.update(cx, |f, cx| {
            f.replace_text_in_range(None, "orbit", window, cx)
        });
        // A native IME can send the command after committing its marked
        // text, in the same input dispatch.
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    draw_sidebar_frame(&mut h);
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), pane);
    assert_eq!(field.read_with(&h.cx, |f, _| f.text().to_owned()), "orbit");
    h.view.update(&mut h.cx, |v, cx| {
        v.sidebar.update(cx, |s, cx| {
            s.model.repos.remove(0);
            cx.notify();
        })
    });
    h.keys("enter");
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), pane);
    assert_eq!(field.read_with(&h.cx, |f, _| f.text().to_owned()), "orbit");
    h.keys("escape");
    draw_sidebar_frame(&mut h);
    assert!(h.cx.debug_bounds("project-filter").is_none());
    assert!(h.read(|v, _| !v.sidebar_visible
        && v.config.project_collapsed
        && v.config.project_sections[0].collapsed));
}

#[gpui::test]
fn codex_choice_revalidates_the_answer_and_file_before_launch(cx: &mut TestAppContext) {
    use serde_json::json;
    use std::fs;
    let mut h = Harness::open(cx, "choose-html", |home| {
        let root = home.home.join("Pages");
        fs::create_dir_all(&root).unwrap();
        for file in ["보고 (1).HTML", "other.htm"] {
            fs::write(root.join(file), "original").unwrap();
        }
        let folder = home.home.join(".codex/sessions");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("rollout-otherabc.jsonl"), "{}").unwrap();
        let events = [
            json!({"type":"session_meta","payload":{"id":"abc","cwd":root}}),
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"1"}}),
            json!({"type":"turn_context","payload":{"cwd":root,"turn_id":"1"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"[A](<보고 (1).HTML>) [again](./보고%20(1).HTML) [B](other.htm) [gone](gone.htm)"}]}}),
            json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"1"}}),
        ];
        fs::write(
            folder.join("rollout-abc.jsonl"),
            events.map(|v| v.to_string()).join("\n"),
        )
        .unwrap();
    });
    h.wait_prompt();
    let pane = h.read(|v, _| v.ws.focused_pane().unwrap());
    h.hook_from(
        "codex",
        Some(pane.raw()),
        &h.home.home,
        HookKind::Stopped,
        "abc",
    );
    h.wait_for("codex hook", |v, _| {
        v.ws.pane(pane)
            .unwrap()
            .agent_session
            .as_ref()
            .is_some_and(|s| s.session == "abc")
    });
    h.cx.update(|window, _| window.activate_window());
    let choose = |h: &mut Harness| {
        h.keys("cmd-shift-b");
        h.wait_for("HTML chooser", |v, _| {
            v.palette.is_some()
                || v.notifications
                    .latest()
                    .is_some_and(|s| s.contains("verify"))
        });
        assert!(
            h.read(|v, _| v.palette.is_some()),
            "{:?}",
            h.read(|v, _| v.notifications.latest().map(str::to_owned))
        );
    };
    choose(&mut h);
    h.keys("escape");
    assert!(h.system.0.borrow().opened_files.is_empty());
    choose(&mut h);
    h.keys("down enter");
    let b = h.home.home.join("Pages/other.htm");
    assert_eq!(h.system.0.borrow().opened_files, std::slice::from_ref(&b));
    choose(&mut h);
    fs::write(b, "changed after selection").unwrap();
    h.keys("down enter");
    assert!(h.read(|v, _| v.notifications.latest().unwrap().contains("file changed")));
    choose(&mut h);
    fs::write(h.home.home.join(".codex/sessions/rollout-abc.jsonl"), "{").unwrap();
    h.keys("enter");
    assert!(h.read(|v, _| {
        v.notifications
            .latest()
            .unwrap()
            .contains("conversation changed")
    }));
    assert_eq!(h.system.0.borrow().opened_files.len(), 1);
}
