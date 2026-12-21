//! Mermaid diagrams in the output open in the offline viewer.

use std::rc::Rc;

use gpui::{TestAppContext, point};

use super::harness::Harness;

#[gpui::test]
fn mermaid_output_opens_in_the_offline_viewer(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "mermaid", |_| {});
    h.wait_prompt();
    h.type_text("clear; printf '```mermaid\\nflowchart LR\\n  A --> B\\n```\\n'");
    h.keys("enter");
    let term = h.focused_terminal();
    h.wait_for("the diagram to be found", {
        let term = term.clone();
        move |_, cx| !term.read(cx).frame().diagrams.is_empty()
    });

    // cmd-click inside the block.
    let (geometry, row) = h.read(|_, cx| {
        let t = term.read(cx);
        (t.geometry.unwrap(), t.frame().diagrams[0].first_row + 1)
    });
    let at = point(
        geometry.origin.x + geometry.cell_width * 3.5,
        geometry.origin.y + geometry.line_height * (f32::from(row) + 0.5),
    );
    h.cx.simulate_mouse_move(at, None, crate::platform::link_modifiers());
    h.cx.simulate_click(at, crate::platform::link_modifiers());
    let page = {
        let opened = &h.system.0.borrow().opened_files;
        assert_eq!(opened.len(), 1);
        opened[0].clone()
    };
    assert_eq!(page.extension().unwrap(), "html");
    let html = std::fs::read_to_string(&page).unwrap();
    assert!(html.contains("flowchart LR\n  A --&gt; B\n"), "{html}");
    let script = html
        .split("<script src=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap();
    assert!(page.parent().unwrap().join(script).is_file());

    // The palette finds the last diagram in the scrollback.
    h.keys("cmd-shift-p");
    h.type_text("View last diagram");
    h.keys("enter");
    let system = Rc::clone(&h.system);
    h.wait_for("the palette to open the viewer", move |_, _| {
        system.0.borrow().opened_files.len() == 2
    });
    assert_eq!(h.system.0.borrow().opened_files[1], page);
}

#[gpui::test]
fn a_table_below_codex_diagram_source_stays_out_of_the_viewer(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "mermaid-codex", |_| {});
    h.wait_prompt();
    // Codex shows a diagram it cannot draw as indented source and indents
    // the cells of the table below one column deeper than the header.
    h.type_text(
        "clear; printf '  flowchart TB\\n      C --> D\\n\\n   서비스   기능\\n   API      재화\\n\\n  끝\\n'",
    );
    h.keys("enter");
    let term = h.focused_terminal();
    h.wait_for("the diagram above the table", {
        let term = term.clone();
        move |_, cx| {
            let frame = term.read(cx).frame();
            frame.diagrams.len() == 1 && frame.diagrams[0].source.starts_with("flowchart TB")
        }
    });
    let (geometry, diagram) = h.read(|_, cx| {
        let t = term.read(cx);
        (t.geometry.unwrap(), t.frame().diagrams[0].clone())
    });
    assert_eq!(diagram.source, "flowchart TB\n    C --> D\n");
    assert_eq!(diagram.last_row, diagram.first_row + 1);

    // cmd-click the header: the page holds the diagram and not the table.
    let at = point(
        geometry.origin.x + geometry.cell_width * 3.5,
        geometry.origin.y + geometry.line_height * (f32::from(diagram.first_row) + 0.5),
    );
    h.cx.simulate_mouse_move(at, None, crate::platform::link_modifiers());
    h.cx.simulate_click(at, crate::platform::link_modifiers());
    let page = {
        let opened = &h.system.0.borrow().opened_files;
        assert_eq!(opened.len(), 1);
        opened[0].clone()
    };
    let html = std::fs::read_to_string(&page).unwrap();
    assert!(
        html.contains("flowchart TB\n    C --&gt; D\n</pre>"),
        "{html}"
    );
    assert!(!html.contains("서비스"), "{html}");
}
