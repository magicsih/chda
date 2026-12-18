//! Multi-repo projects: a folder of repositories added as one project, a
//! worktree folder holding the same branch in each repository, and the
//! agent, note, preparation, MCP and deletion flows on it.

use std::path::{Path, PathBuf};

use chda_core::agents::HookKind;
use chda_core::agents::control::Request;
use chda_core::{AgentStatus, GUIDANCE_MARKER};
use gpui::TestAppContext;

use super::harness::{Harness, git};
use super::mcp::ask;
use crate::sidebar_view::SidebarEvent;
use crate::workspace_view::MenuAction;
use crate::workspace_view::preparation::PreparationStage;

/// A git repository with one commit at `dir`.
fn repo_at(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn click(h: &mut Harness, selector: &str) {
    h.cx.run_until_parked();
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    let bounds =
        h.cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing control {selector}"));
    h.cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    h.cx.run_until_parked();
}

fn act(h: &mut Harness, action: MenuAction) {
    h.cx.update(|window, cx| {
        h.view
            .update(cx, |v, cx| v.run_menu_action(action, window, cx))
    });
    h.cx.run_until_parked();
}

/// The member worktrees of the task row at `task`, once it lists `count`.
fn wait_members(h: &mut Harness, task: &Path, count: usize) -> Vec<PathBuf> {
    let t = task.to_path_buf();
    h.wait_for(
        &format!("{count} members in {}", task.display()),
        move |v, cx| {
            v.sidebar
                .read(cx)
                .model
                .multi_repo_task(&t)
                .is_some_and(|(_, w)| w.members.len() == count)
        },
    );
    h.read(|v, cx| {
        v.sidebar
            .read(cx)
            .model
            .multi_repo_task(task)
            .map(|(_, w)| w.members.clone())
            .unwrap()
    })
}

/// A config with the multi-repo project `root` of `members`.
fn project(root: &Path, members: &[PathBuf]) -> chda_config::ChdaConfig {
    chda_config::ChdaConfig {
        repos: std::iter::once(root.to_path_buf())
            .chain(members.iter().cloned())
            .collect(),
        multi_repo_projects: [(
            root.to_path_buf(),
            chda_config::MultiRepoProject {
                repos: members.to_vec(),
            },
        )]
        .into(),
        ..Default::default()
    }
}

fn tabs(h: &Harness) -> usize {
    h.read(|v, _| v.ws.tabs().len())
}

/// A folder of repositories offered as one project, a worktree in each from
/// one sheet, agents and terminals routed to the right row, a shared note,
/// another repository added later, MCP's answers, and one deletion.
#[gpui::test]
fn a_folder_of_repositories_works_as_one_project(cx: &mut TestAppContext) {
    let mut acme = PathBuf::new();
    let mut h = Harness::open(cx, "multi", |home| {
        acme = home.home.join("work/acme");
        repo_at(&acme.join("api"));
        repo_at(&acme.join("web"));
        std::fs::create_dir_all(acme.join("docs")).unwrap();
        home.fake_claude();
    });
    h.wait_prompt();
    let (api, web) = (acme.join("api"), acme.join("web"));

    // Adding the folder offers it as one project of the repositories in it.
    let folder = acme.clone();
    h.cx.update(|window, cx| {
        h.view.update(cx, |v, cx| {
            v.on_sidebar_event(SidebarEvent::AddRepos(vec![folder]), window, cx)
        })
    });
    h.cx.run_until_parked();
    let (message, detail) = h.cx.pending_prompt().expect("asks what to do");
    assert_eq!(message, "acme is not a git repository.");
    assert!(detail.contains("2 repositories"), "{detail}");
    h.cx.simulate_prompt_answer("Add as multi-repo project");
    h.wait_for("the project and its repositories", {
        let acme = acme.clone();
        move |v, cx| {
            v.sidebar
                .read(cx)
                .model
                .repos
                .iter()
                .any(|r| r.path == acme && r.is_multi_repo())
        }
    });
    let saved = chda_config::ChdaConfig::load(&h.home.config).unwrap();
    assert_eq!(saved.repos, vec![acme.clone(), api.clone(), web.clone()]);
    assert_eq!(
        saved.multi_repo_members(&acme),
        Some(&[api.clone(), web.clone()][..])
    );
    h.cx.run_until_parked();
    assert!(h.cx.debug_bounds("repo-members-0").is_some(), "2 repos tag");

    // One sheet: every repository checked, a branch name, the folder it makes.
    let r = acme.clone();
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.open_sheet(r, window, cx)));
    assert_eq!(
        h.read(|v, _| v.sheet_members()),
        Some(vec![("api".into(), true), ("web".into(), true)])
    );
    h.type_text("feat/login");
    h.keys("enter");
    let task = acme.parent().unwrap().join("acme.worktrees/feat-login");
    let members = wait_members(&mut h, &task, 2);
    assert_eq!(members, vec![task.join("api"), task.join("web")]);
    for repo in [&api, &web] {
        assert_eq!(
            git_out(
                &task.join(repo.file_name().unwrap()),
                &["branch", "--show-current"]
            ),
            "feat/login"
        );
    }
    let agents = std::fs::read_to_string(task.join("AGENTS.md")).unwrap();
    assert!(agents.starts_with(GUIDANCE_MARKER), "{agents}");
    assert!(
        agents.contains("`api/`") && agents.contains("`web/`"),
        "{agents}"
    );
    let claude = std::fs::read_to_string(task.join("CLAUDE.md")).unwrap();
    assert!(claude.contains("@AGENTS.md"), "{claude}");

    // The default action opened a terminal in the task folder.
    h.wait_for("a terminal in the task folder", {
        let task = task.clone();
        move |v, cx| {
            v.sidebar
                .read(cx)
                .model
                .worktree_for_path(&task)
                .is_some_and(|(_, w)| w.path == task && w.panes.len() == 1)
        }
    });
    h.run("pwd", &task.to_string_lossy());
    assert_eq!(h.read(|v, cx| v.title_bar_text(cx).0), "acme - feat/login");

    // An agent in the task folder shows on the task row, one inside a
    // repository on that repository's worktree.
    h.hook(None, &task, HookKind::PromptSubmitted);
    h.hook(None, &task.join("web"), HookKind::WaitingInput);
    h.wait_for("each status on its own row", {
        let (task, web) = (task.clone(), task.join("web"));
        move |v, cx| {
            let model = &v.sidebar.read(cx).model;
            model
                .worktree_for_path(&task)
                .is_some_and(|(_, w)| w.status() == AgentStatus::Working)
                && model.worktree_for_path(&web).is_some_and(|(r, w)| {
                    r.path.ends_with("web") && w.status() == AgentStatus::WaitingInput
                })
        }
    });

    // Sessions names the task's terminal after the project and branch.
    h.wait_for("the Sessions row of the task terminal", {
        let task = task.clone();
        move |v, cx| {
            v.sidebar.read(cx).model.sessions.iter().any(|r| {
                r.cwd.as_deref() == Some(task.as_path())
                    && r.repo.as_deref() == Some("acme")
                    && r.branch.as_deref() == Some("feat/login")
            })
        }
    });

    // A member chip opens that repository's worktree, and its right-click
    // menu is that worktree's own.
    let chip = format!("member:{}", task.join("api").display());
    click(&mut h, &chip);
    h.wait_for("a terminal in the api worktree", {
        let api = task.join("api");
        move |v, cx| {
            v.sidebar
                .read(cx)
                .model
                .worktree_for_path(&api)
                .is_some_and(|(r, w)| r.path.ends_with("api") && w.panes.len() == 1)
        }
    });
    h.run("pwd", &task.join("api").to_string_lossy());
    let at =
        h.cx.debug_bounds(Box::leak(chip.into_boxed_str()))
            .unwrap()
            .center();
    h.cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    h.cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    h.cx.run_until_parked();
    let first = h.read(|v, _| v.context_menu.as_ref().map(|m| m.items[0].1.clone()));
    assert!(
        matches!(&first, Some(MenuAction::OpenTerminal(p)) if *p == task.join("api")),
        "{first:?}"
    );
    h.keys("escape");

    // One note for the task: every branch gets it, and so does AGENTS.md.
    h.cx.update(|window, cx| {
        h.view.update(cx, |v, cx| {
            v.open_note_sheet(acme.clone(), "feat/login".into(), window, cx)
        })
    });
    h.type_text("Sign in with passkeys");
    h.keys("enter");
    for repo in [&api, &web] {
        let repo = repo.clone();
        h.wait_for("the note on each branch", move |_, _| {
            git_out(&repo, &["config", "branch.feat/login.description"]) == "Sign in with passkeys"
        });
    }
    let file = task.join("AGENTS.md");
    h.wait_for("the note in AGENTS.md", move |_, _| {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("Sign in with passkeys"))
    });

    // MCP lists the task with its members and sends creation to the app.
    let reply = ask(&mut h, Request::ListWorktrees { cwd: task.clone() });
    assert!(reply.ok, "{}", reply.message);
    let listed = reply.data["worktrees"].clone();
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["path"] == serde_json::json!(task))
        .expect("the task row")
        .clone();
    assert_eq!(row["members"], serde_json::json!(members));
    let reply = ask(
        &mut h,
        Request::CreateWorktree {
            cwd: task.clone(),
            branch: Some("agent/x".into()),
            base: None,
            note: None,
            open: false,
            agent: None,
        },
    );
    assert!(!reply.ok);
    assert!(
        reply.message.contains("multi-repo project"),
        "{}",
        reply.message
    );
    assert!(git_out(&api, &["branch", "--list", "agent/x"]).is_empty());

    // A third repository joins the project, then this worktree.
    let worker = acme.join("worker");
    repo_at(&worker);
    act(&mut h, MenuAction::EditMembers(acme.clone()));
    let choices = h.read(|v, _| v.members_sheet.as_ref().unwrap().choices.clone());
    let index = choices.iter().position(|(r, _)| *r == worker).unwrap();
    assert!(!choices[index].1, "a new repository starts unchecked");
    click(&mut h, &format!("member-choice-{index}"));
    click(&mut h, "members-save");
    h.wait_for("worker in the project", {
        let (acme, worker) = (acme.clone(), worker.clone());
        move |v, _| {
            v.config
                .multi_repo_members(&acme)
                .is_some_and(|m| m.contains(&worker))
                && v.config.repos.contains(&worker)
        }
    });
    act(
        &mut h,
        MenuAction::PickTaskMember {
            task: task.clone(),
            branch: "feat/login".into(),
        },
    );
    let items = h.read(|v, _| v.context_menu.as_ref().unwrap().items.clone());
    assert_eq!(
        items.len(),
        1,
        "{:?}",
        items.iter().map(|i| &i.0).collect::<Vec<_>>()
    );
    assert_eq!(items[0].0, "Add worker");
    act(&mut h, items[0].1.clone());
    wait_members(&mut h, &task, 3);
    let file = task.join("AGENTS.md");
    h.wait_for("worker in AGENTS.md", move |_, _| {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("`worker/`"))
    });
    // The repository that joins later gets the task's note too.
    assert_eq!(
        git_out(&worker, &["config", "branch.feat/login.description"]),
        "Sign in with passkeys"
    );

    // One confirmation deletes every worktree and branch; the folder stays
    // only for a file chda did not write, and the notification names it.
    std::fs::write(task.join("web/draft.txt"), "unsaved").unwrap();
    std::fs::write(task.join("notes.txt"), "mine").unwrap();
    act(
        &mut h,
        MenuAction::DeleteTask {
            root: acme.clone(),
            task: task.clone(),
            force: false,
        },
    );
    let lines = h.read(|v, _| v.confirm.as_ref().unwrap().lines.clone());
    assert!(lines.iter().any(|l| l.starts_with("web:")), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("Closes the 2 terminals")),
        "{lines:?}"
    );
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.confirm_action(window, cx)));
    h.wait_for("the task gone, its own file kept and named", {
        let task = task.clone();
        move |v, cx| {
            v.sidebar.read(cx).model.multi_repo_task(&task).is_none()
                && v.notifications
                    .newest()
                    .iter()
                    .any(|e| e.message.contains("notes.txt"))
        }
    });
    let mut left: Vec<String> = std::fs::read_dir(&task)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, vec!["notes.txt"]);
    assert_eq!(tabs(&h), 1, "the task's terminals are closed");
    for repo in [&api, &web, &worker] {
        assert!(git_out(repo, &["branch", "--list", "feat/login"]).is_empty());
    }
    assert!(
        acme.join("docs").is_dir(),
        "the project folder is untouched"
    );
}

/// A repository that cannot take the branch stops creation and leaves
/// nothing behind in the others.
#[gpui::test]
fn creation_that_fails_in_one_repository_leaves_nothing_behind(cx: &mut TestAppContext) {
    let mut acme = PathBuf::new();
    let mut h = Harness::open(cx, "multi-fail", |home| {
        acme = home.home.join("work/acme");
        let (api, web) = (acme.join("api"), acme.join("web"));
        repo_at(&api);
        repo_at(&web);
        // `web` already has the branch checked out in another worktree.
        git(
            &web,
            &["worktree", "add", "-q", "-b", "busy", "../web-busy"],
        );
        project(&acme, &[api, web]).save(&home.config).unwrap();
    });
    h.wait_prompt();
    let r = acme.clone();
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.open_sheet(r, window, cx)));
    h.type_text("busy");
    h.keys("enter");
    h.wait_for("the error in the sheet", |v, _| v.sheet_error().is_some());
    let error = h.read(|v, _| v.sheet_error().unwrap().to_owned());
    assert!(error.starts_with("web:"), "{error}");
    let task = acme.parent().unwrap().join("acme.worktrees/busy");
    assert!(!task.exists());
    assert!(git_out(&acme.join("api"), &["branch", "--list", "busy"]).is_empty());
    assert_eq!(tabs(&h), 1);
}

/// In the default 960x640 window the sheet of a six-repository project
/// scrolls its fields, not its buttons: Create stays in view, and where
/// the worktrees go comes before the long repository list.
#[gpui::test]
fn a_tall_sheet_keeps_its_buttons_in_view(cx: &mut TestAppContext) {
    let mut shop = PathBuf::new();
    let mut h = Harness::open(cx, "multi-tall", |home| {
        shop = home.home.join("work/shop");
        let members: Vec<PathBuf> = ["auth", "billing", "catalog", "gateway", "notify", "search"]
            .iter()
            .map(|name| shop.join(name))
            .collect();
        for member in &members {
            repo_at(member);
        }
        project(&shop, &members).save(&home.config).unwrap();
    });
    h.wait_prompt();
    h.cx.simulate_resize(gpui::size(gpui::px(960.0), gpui::px(640.0)));
    let r = shop.clone();
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.open_sheet(r, window, cx)));
    h.cx.run_until_parked();
    h.cx.update(|window, cx| window.simulate_next_frame(cx));
    let panel = h.cx.debug_bounds("form-panel").expect("the sheet is drawn");
    let body =
        h.cx.debug_bounds("form-body")
            .expect("the fields are drawn");
    for control in ["form-cancel", "form-submit"] {
        let button = h.cx.debug_bounds(control).expect("its buttons are drawn");
        assert!(
            button.top() >= panel.top() && button.bottom() <= panel.bottom(),
            "{control} {button:?} is outside the sheet {panel:?}"
        );
    }
    // The repository list grows with the project; where the worktrees go
    // sits above it, so it starts in view.
    let destination =
        h.cx.debug_bounds("sheet-destination")
            .expect("the destination");
    let first = h.cx.debug_bounds("task-member-0").expect("the list");
    assert!(
        destination.bottom() <= first.top() && destination.top() < body.bottom(),
        "the destination {destination:?} is below the list {first:?} or the fields {body:?}"
    );
    click(&mut h, "form-submit");
    let task = shop.parent().unwrap().join("shop.worktrees");
    h.wait_for("the worktrees", move |_, _| task.exists());
}

/// A member's preparation runs before anything opens; the task folder
/// waits for it and opens after Open.
#[gpui::test]
fn the_task_folder_opens_after_its_members_preparation(cx: &mut TestAppContext) {
    let mut acme = PathBuf::new();
    let mut h = Harness::open(cx, "multi-prep", |home| {
        acme = home.home.join("work/acme");
        let (api, web) = (acme.join("api"), acme.join("web"));
        repo_at(&api);
        repo_at(&web);
        let mut config = project(&acme, &[api.clone(), web]);
        config.repo_preparation.insert(
            api,
            chda_config::PreparationPlan {
                files: vec![],
                commands: vec!["printf ready > prepared".into()],
            },
        );
        config.save(&home.config).unwrap();
    });
    h.wait_prompt();
    let r = acme.clone();
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.open_sheet(r, window, cx)));
    h.type_text("prep");
    h.keys("enter");
    let task = acme.parent().unwrap().join("acme.worktrees/prep");
    let api = task.join("api");
    h.wait_for("the api review", {
        let api = api.clone();
        move |v, _| {
            v.preparation_jobs
                .get(&api)
                .is_some_and(|j| matches!(j.stage, PreparationStage::Review))
        }
    });
    assert_eq!(
        h.read(|v, _| v.preparation_jobs[&api].task.clone()),
        Some(task.clone())
    );
    assert!(h.cx.debug_bounds("preparation-task").is_some());
    assert_eq!(tabs(&h), 1, "nothing opens before preparation");

    // The task folder holds the preparing repository: it cannot open yet.
    h.cx.update(|window, cx| {
        h.view
            .update(cx, |v, cx| v.open_worktree(&task, window, cx))
    });
    h.cx.run_until_parked();
    assert_eq!(tabs(&h), 1, "the task folder waits for its members");

    click(&mut h, "preparation-start");
    h.wait_for("preparation complete", {
        let api = api.clone();
        move |v, _| {
            v.preparation_jobs
                .get(&api)
                .is_some_and(|j| matches!(j.stage, PreparationStage::Complete))
        }
    });
    assert_eq!(
        std::fs::read_to_string(api.join("prepared")).unwrap(),
        "ready"
    );
    act(&mut h, MenuAction::PreparationRun(api.clone()));
    click(&mut h, "preparation-open");
    h.wait_prompt();
    assert_eq!(tabs(&h), 2);
    h.run("pwd", &task.to_string_lossy());
}

/// A terminal in a task folder comes back after a restart on the task row,
/// with the project and branch in the title.
#[gpui::test]
fn a_task_terminal_is_restored_on_its_row(cx: &mut TestAppContext) {
    let mut acme = PathBuf::new();
    let mut h = Harness::open(cx, "multi-restore", |home| {
        acme = home.home.join("work/acme");
        let (api, web) = (acme.join("api"), acme.join("web"));
        repo_at(&api);
        repo_at(&web);
        project(&acme, &[api, web]).save(&home.config).unwrap();
    });
    h.wait_prompt();
    let r = acme.clone();
    h.cx.update(|window, cx| h.view.update(cx, |v, cx| v.open_sheet(r, window, cx)));
    h.type_text("restore-me");
    h.keys("enter");
    let task = acme.parent().unwrap().join("acme.worktrees/restore-me");
    wait_members(&mut h, &task, 2);
    h.wait_prompt();
    h.run("pwd", &task.to_string_lossy());

    let (mut cx2, view2) = h.reopen();
    super::harness::wait_until(&mut cx2, &view2, "the restored task terminal", {
        let task = task.clone();
        move |v, cx| {
            v.sidebar
                .read(cx)
                .model
                .multi_repo_task(&task)
                .is_some_and(|(_, w)| w.panes.len() == 1 && w.members.len() == 2)
        }
    });
    view2.read_with(&cx2, |v, cx| {
        assert_eq!(v.title_bar_text(cx).0, "acme - restore-me");
    });
}
