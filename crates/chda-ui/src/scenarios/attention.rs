//! App-wide attention navigation, driven through real window bindings and hooks.

use chda_core::agents::{HookEvent, HookKind, ipc};
use chda_core::{AgentStatus, PaneId};
use gpui::{Entity, TestAppContext, VisualTestContext};

use super::harness::{Harness, wait_until};
use crate::workspace_view::{PaneDestination, WorkspaceView};

fn row(h: &mut Harness, pane: PaneId) -> Option<gpui::Bounds<gpui::Pixels>> {
    h.cx.run_until_parked();
    let selector = Box::leak(format!("attention-pane-{}", pane.raw()).into_boxed_str());
    h.cx.debug_bounds(selector)
}

fn report(h: &Harness, pane: PaneId, kind: HookKind, timestamp: u64) {
    ipc::send(
        &ipc::socket_path(&h.home.data),
        &HookEvent {
            child: None,
            agent: "claude".into(),
            session_id: format!("attention-{}", pane.raw()),
            cwd: h.home.home.clone(),
            kind,
            timestamp,
            pane: Some(pane.raw()),
        },
    )
    .unwrap();
}

fn keep_agent_pane_running(cx: &mut VisualTestContext, view: &Entity<WorkspaceView>) {
    // A foreground process keeps zsh from redrawing a prompt when a split
    // resizes, which would correctly end the synthetic agent.
    cx.simulate_input("printf 'attention-%s\\n' ready; exec cat");
    cx.simulate_keystrokes("enter");
    wait_until(cx, view, "the foreground process", |v, cx| {
        v.focused_text(cx)
            .lines()
            .any(|line| line.trim() == "attention-ready")
    });
}

#[gpui::test]
fn attention_orders_rows_across_windows_and_reveals_failed_output(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "attention", |home| {
        std::fs::write(
            &home.config,
            r#"
[[commands]]
name = "attention failure"
run = "printf 'retained failure marker\n'; exit 7"
key = "cmd-shift-y"
"#,
        )
        .unwrap();
    });
    h.wait_prompt();
    h.keys("cmd-shift-a");
    assert!(h.cx.debug_bounds("attention-empty").is_some());
    h.keys("escape");

    let origin = h.read(|v, _| v.ws.focused_pane().unwrap());
    h.keys("cmd-d");
    h.wait_prompt();
    let waiting = h.read(|v, _| v.ws.focused_pane().unwrap());
    keep_agent_pane_running(&mut h.cx, &h.view);
    h.keys("cmd-shift-y");
    h.wait_for("the command failure", |v, _| {
        v.ws.focused_pane()
            .is_some_and(|p| v.ws.pane(p).unwrap().previous_run.is_some())
    });
    let failed = h.read(|v, _| v.ws.focused_pane().unwrap());
    let env = h.read(|v, _| v.env.clone());
    let handle =
        h.cx.update(|_, cx| crate::open_workspace_window(None, env, cx));
    let mut other_cx = VisualTestContext::from_window(handle.into(), cx);
    let other = handle.root(&mut other_cx).unwrap();
    wait_until(&mut other_cx, &other, "other shell", |v, cx| {
        v.focused_prompt_ready(cx)
    });
    let completed = other.read_with(&other_cx, |v, _| v.ws.focused_pane().unwrap());
    keep_agent_pane_running(&mut other_cx, &other);
    other_cx.simulate_keystrokes(crate::platform::shortcut("cmd-t"));
    wait_until(&mut other_cx, &other, "other tab", |v, cx| {
        v.ws.focused_pane() != Some(completed) && v.focused_prompt_ready(cx)
    });
    let working = other.read_with(&other_cx, |v, _| v.ws.focused_pane().unwrap());
    keep_agent_pane_running(&mut other_cx, &other);
    other_cx.simulate_keystrokes(crate::platform::shortcut("cmd-d"));
    wait_until(&mut other_cx, &other, "completion split", |v, cx| {
        v.ws.focused_pane() != Some(working) && v.focused_prompt_ready(cx)
    });
    let also_completed = other.read_with(&other_cx, |v, _| v.ws.focused_pane().unwrap());
    keep_agent_pane_running(&mut other_cx, &other);
    other_cx.simulate_keystrokes(crate::platform::shortcut("cmd-d"));
    wait_until(
        &mut other_cx,
        &other,
        "a different foreground split",
        |v, cx| v.ws.focused_pane() != Some(also_completed) && v.focused_prompt_ready(cx),
    );
    let return_to = other.read_with(&other_cx, |v, _| v.ws.focused_pane().unwrap());
    let home = h.home.home.clone();
    let at = crate::terminal_view::now_ms();
    h.hook(Some(waiting.raw()), &home, HookKind::WaitingInput);
    report(&h, also_completed, HookKind::Stopped, at);
    report(&h, completed, HookKind::Stopped, at);
    h.hook(Some(working.raw()), &home, HookKind::PromptSubmitted);
    wait_until(&mut other_cx, &other, "background completion", |v, _| {
        v.ws.pane(completed)
            .unwrap()
            .agent
            .as_ref()
            .is_some_and(|a| a.status == AgentStatus::Review)
    });
    h.keys("cmd-shift-a");
    assert!(row(&mut h, waiting).unwrap().top() < row(&mut h, failed).unwrap().top());
    assert!(row(&mut h, failed).unwrap().top() < row(&mut h, completed).unwrap().top());
    assert!(row(&mut h, completed).unwrap().top() < row(&mut h, also_completed).unwrap().top());
    assert!(row(&mut h, working).is_none());
    assert!(row(&mut h, origin).is_none());
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), Some(failed));
    h.keys("down enter");
    assert!(h.cx.debug_bounds("attention-panel").is_none());
    assert!(h.cx.debug_bounds("previous-copy").is_some());
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), Some(failed));

    // Click the completion from a different window, consuming that row.
    h.keys("cmd-shift-a");
    let position = row(&mut h, completed).unwrap().center();
    h.cx.simulate_click(position, Default::default());
    h.cx.run_until_parked();
    assert!(h.cx.debug_bounds("attention-panel").is_none());
    assert_eq!(
        other.read_with(&other_cx, |v, _| v.ws.focused_pane()),
        Some(completed)
    );
    other_cx.update(|window, cx| {
        other.update(cx, |v, cx| {
            assert!(v.ws.focus_pane(return_to));
            v.focus(window, cx);
        })
    });
    report(&h, completed, HookKind::Stopped, at);
    // A subsequent event proves the socket delivered the replay first.
    report(&h, working, HookKind::Idle, at + 1000);
    wait_until(
        &mut other_cx,
        &other,
        "the event after the replay",
        |v, _| {
            v.ws.pane(working)
                .unwrap()
                .agent
                .as_ref()
                .is_some_and(|a| a.status == AgentStatus::Idle)
        },
    );
    h.keys("cmd-shift-a");
    assert!(row(&mut h, completed).is_none());
    assert!(row(&mut h, also_completed).is_some());
    assert!(row(&mut h, waiting).is_some());
    h.keys("enter");
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), Some(waiting));
    assert!(h.read(|v, _| v.ws.pane(waiting).unwrap().agent.as_ref().unwrap().seen));
}

#[gpui::test]
fn attention_keeps_the_selected_identity_as_rows_reorder_move_and_disappear(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::open(cx, "attention-selection", |_| {});
    h.wait_prompt();
    let origin = h.read(|v, _| v.ws.focused_pane().unwrap());
    let env = h.read(|v, _| v.env.clone());
    let handle =
        h.cx.update(|_, cx| crate::open_workspace_window(None, env, cx));
    let mut other_cx = VisualTestContext::from_window(handle.into(), cx);
    let other = handle.root(&mut other_cx).unwrap();
    wait_until(&mut other_cx, &other, "other shell", |v, cx| {
        v.focused_prompt_ready(cx)
    });
    let selected = other.read_with(&other_cx, |v, _| v.ws.focused_pane().unwrap());
    keep_agent_pane_running(&mut other_cx, &other);
    for pane_count in [2, 3] {
        other_cx.simulate_keystrokes(crate::platform::shortcut("cmd-d"));
        wait_until(
            &mut other_cx,
            &other,
            "split shell finishes startup",
            |v, cx| {
                v.ws.active_tab().unwrap().panes().len() == pane_count && v.focused_prompt_ready(cx)
            },
        );
        if pane_count == 2 {
            keep_agent_pane_running(&mut other_cx, &other);
        }
    }
    let panes = other.read_with(&other_cx, |v, _| v.ws.active_tab().unwrap().panes());
    let newer = panes[1];
    let at = crate::terminal_view::now_ms();
    report(&h, newer, HookKind::WaitingInput, at);
    report(&h, selected, HookKind::WaitingInput, at);
    report(&h, selected, HookKind::WaitingInput, at);
    wait_until(&mut other_cx, &other, "same-time waits", |v, _| {
        [selected, newer].into_iter().all(|pane| {
            v.ws.pane(pane)
                .unwrap()
                .agent
                .as_ref()
                .is_some_and(|a| a.status == AgentStatus::WaitingInput)
        })
    });
    h.type_text("echo unsent-attention");
    h.keys("cmd-shift-a");
    assert!(row(&mut h, selected).unwrap().top() < row(&mut h, newer).unwrap().top());
    report(&h, newer, HookKind::PromptSubmitted, at + 1);
    report(&h, newer, HookKind::WaitingInput, at + 2);
    wait_until(&mut other_cx, &other, "reordered waits", |v, _| {
        v.ws.pane(newer).unwrap().agent.as_ref().unwrap().since == at + 2
    });
    assert!(row(&mut h, newer).unwrap().top() < row(&mut h, selected).unwrap().top());

    other_cx.update(|window, cx| {
        other.update(cx, |v, cx| {
            v.move_pane(selected, PaneDestination::Window(None), window, cx)
        })
    });
    h.wait_for("selected pane route moved to a new window", |v, _| {
        let registry = v.env.windows.borrow();
        registry.entries.len() == 3
            && registry
                .entries
                .iter()
                .any(|e| e.window != handle.into() && e.panes.contains_key(&selected))
    });
    assert!(row(&mut h, selected).is_some());
    h.keys("enter");
    assert!(h.cx.debug_bounds("attention-panel").is_none());
    assert!(h.read(|v, _| {
        let registry = v.env.windows.borrow();
        registry.entries.iter().any(|e| {
            Some(e.window.window_id()) == registry.active && e.panes.contains_key(&selected)
        })
    }));

    // The remaining wait disappears while selected. Enter must do nothing.
    h.keys("cmd-shift-a");
    assert!(row(&mut h, newer).unwrap().top() < row(&mut h, selected).unwrap().top());
    report(&h, newer, HookKind::SessionEnd, at + 3);
    wait_until(&mut other_cx, &other, "remaining session ends", |v, _| {
        v.ws.pane(newer).unwrap().agent.is_none()
    });
    h.keys("enter");
    assert!(h.cx.debug_bounds("attention-unavailable").is_some());
    assert!(row(&mut h, selected).is_some());
    assert_eq!(h.read(|v, _| v.ws.focused_pane()), Some(origin));
    h.keys("escape enter");
    h.wait_for("original unsent input", |v, cx| {
        v.focused_text(cx)
            .lines()
            .any(|line| line.trim() == "unsent-attention")
    });
}
