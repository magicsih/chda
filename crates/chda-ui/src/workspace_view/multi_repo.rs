//! Multi-repo projects in the window: their rows, menus, the repository
//! choice in the new worktree sheet, the members sheet, and creating,
//! growing and deleting task folders. The git and file work lives in
//! `chda_core::multi_repo`.
use super::*;
use gpui::ElementId;
use std::collections::HashSet;

/// A member repository in the new worktree sheet of a multi-repo project.
pub(crate) struct MemberChoice {
    pub(crate) repo: PathBuf,
    pub(crate) selected: bool,
    /// Local branches it has: a branch named like one of these is checked
    /// out instead of created.
    branches: Vec<String>,
}

impl MemberChoice {
    pub(crate) fn name(&self) -> String {
        self.repo
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub(crate) fn has_branch(&self, branch: &str) -> bool {
        self.branches.iter().any(|b| b == branch)
    }
}

/// "Edit repositories" for a multi-repo project, or "Use as multi-repo
/// project" for a plain folder.
pub(crate) struct MembersSheet {
    pub(crate) root: PathBuf,
    /// Registered repositories and whether they are members, children of the
    /// root first.
    pub(crate) choices: Vec<(PathBuf, bool)>,
    pub(crate) error: Option<String>,
}

impl WorkspaceView {
    /// The member repositories of `root` when it is a multi-repo project.
    pub(super) fn multi_repo_members(&self, root: &Path) -> Option<Vec<PathBuf>> {
        self.config
            .multi_repo_projects
            .contains_key(root)
            .then(|| self.config.usable_multi_repo_members(root))
    }

    /// Show a multi-repo project's rows from its members' worktree lists.
    /// Task folders whose members changed get their guidance files
    /// rewritten in the background.
    pub(super) fn refresh_multi_repo(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let Some(members) = self.multi_repo_members(&root) else {
            return;
        };
        let before = self.worktree_paths(cx);
        let config = self.config.clone();
        let (changed, gone) = self.sidebar.update(cx, |s, cx| {
            let old: Vec<(PathBuf, Vec<PathBuf>, Option<String>, bool)> = s
                .model
                .repos
                .iter()
                .filter(|r| r.path == root && r.is_multi_repo())
                .flat_map(|r| r.worktrees.iter())
                .map(|w| {
                    let busy = w.busy.is_some();
                    (w.path.clone(), w.members.clone(), w.note.clone(), busy)
                })
                .collect();
            s.model
                .set_multi_repo(&root, members, |b| config.multi_repo_task_path(&root, b));
            if let Some(r) = s.model.repo_mut(&root) {
                r.error = (!root.is_dir()).then(|| format!("{} is missing", root.display()));
            }
            cx.notify();
            let rows: Vec<&chda_core::WorktreeEntry> = s
                .model
                .repos
                .iter()
                .filter(|r| r.path == root)
                .flat_map(|r| r.worktrees.iter())
                .collect();
            let changed: Vec<chda_core::WorktreeEntry> = rows
                .iter()
                .filter(|w| {
                    !w.is_main
                        && (self.stale_guidance.contains(&w.path)
                            || !old.iter().any(|(p, m, n, _)| {
                                *p == w.path && *m == w.members && *n == w.note
                            }))
                })
                .map(|w| (*w).clone())
                .collect();
            // A task being deleted is not pruned here; its deletion removes
            // the folder itself.
            let gone: Vec<PathBuf> = old
                .into_iter()
                .filter(|(p, _, _, busy)| *p != root && !busy && !rows.iter().any(|w| w.path == *p))
                .map(|(p, _, _, _)| p)
                .collect();
            (changed, gone)
        });
        for task in &changed {
            // Members leaving one by one while the task is deleted must not
            // bring back the files its deletion removes.
            if task.busy.is_some() {
                self.stale_guidance.insert(task.path.clone());
            } else {
                self.stale_guidance.remove(&task.path);
                self.rewrite_task_guidance(task, cx);
            }
        }
        let current: HashSet<PathBuf> = self
            .sidebar
            .read(cx)
            .model
            .repos
            .iter()
            .flat_map(|r| r.worktrees.iter().map(|w| w.path.clone()))
            .collect();
        self.stale_guidance.retain(|p| current.contains(p));
        // A task whose last member was deleted elsewhere leaves only chda's
        // files behind; those go too.
        if !gone.is_empty() {
            cx.background_spawn(async move {
                for task in gone {
                    if let Err(e) = chda_core::prune_task_folder(&task) {
                        eprintln!("chda: removing {}: {e}", task.display());
                    }
                }
            })
            .detach();
        }
        self.sync_panes(cx);
        self.sync_preparation_busy(cx);
        if self.worktree_paths(cx) != before {
            self.refresh_sessions(cx);
        }
    }

    /// Bring a task folder's AGENTS.md and CLAUDE.md up to date with its
    /// members and note; files the user took over stay. The two small files
    /// are written here, in derivation order, so an older member list can
    /// never land after a newer one.
    fn rewrite_task_guidance(&self, task: &chda_core::WorktreeEntry, cx: &mut Context<Self>) {
        // A member listed before its deletion reached the model is not
        // named, and a task with no member folder left gets no files.
        let members: Vec<(PathBuf, PathBuf)> = {
            let model = &self.sidebar.read(cx).model;
            task.members
                .iter()
                .filter(|m| m.is_dir())
                .filter_map(|m| Some((model.worktree_for_path(m)?.0.path.clone(), m.clone())))
                .collect()
        };
        if members.is_empty() {
            return;
        }
        let (path, branch, note) = (
            task.path.clone(),
            task.branch.clone().unwrap_or_default(),
            task.note.clone(),
        );
        if path.is_dir()
            && let Err(e) =
                chda_core::write_task_guidance(&path, &branch, note.as_deref(), &members)
        {
            eprintln!("chda: guidance files in {}: {e}", path.display());
        }
    }

    /// Re-derive the multi-repo projects that group `repo`.
    pub(super) fn refresh_projects_of(&mut self, repo: &Path, cx: &mut Context<Self>) {
        let roots: Vec<PathBuf> = self
            .config
            .multi_repo_projects
            .iter()
            .filter(|(_, p)| p.repos.iter().any(|r| r == repo))
            .map(|(root, _)| root.clone())
            .collect();
        for root in roots {
            self.refresh_multi_repo(root, cx);
        }
    }

    /// The repository choices of the new worktree sheet for `root`.
    pub(super) fn member_choices(&self, root: &Path) -> Vec<MemberChoice> {
        self.multi_repo_members(root)
            .unwrap_or_default()
            .into_iter()
            .map(|repo| MemberChoice {
                branches: chda_core::local_branches(&repo).unwrap_or_default(),
                repo,
                selected: true,
            })
            .collect()
    }

    /// A random branch name that no member has and whose task folder does
    /// not exist yet.
    pub(super) fn task_branch_suggestion(&self, root: &Path, choices: &[MemberChoice]) -> String {
        chda_core::random_branch_name(|name| {
            choices.iter().any(|c| c.has_branch(name))
                || self.config.multi_repo_task_path(root, name).exists()
        })
    }

    pub(super) fn toggle_member_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(choice) = self
            .sheet
            .as_mut()
            .filter(|s| !s.busy)
            .and_then(|s| s.members.as_mut())
            .and_then(|m| m.get_mut(index))
        {
            choice.selected = !choice.selected;
            cx.notify();
        }
    }

    /// Create the sheet's branch in every chosen member, side by side in one
    /// task folder, then prepare and open it like a new worktree.
    pub(super) fn create_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.sheet else {
            return;
        };
        let Some(choices) = &sheet.members else {
            return;
        };
        if sheet.busy {
            return;
        }
        let members: Vec<PathBuf> = choices
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.repo.clone())
            .collect();
        if members.is_empty() {
            sheet.error = Some("Check at least one repository.".into());
            cx.notify();
            return;
        }
        let branch = match sheet.input.read(cx).text().trim() {
            "" => sheet.suggestion.clone(),
            typed => typed.to_owned(),
        };
        let note = sheet.note.read(cx).text().trim().to_owned();
        let root = sheet.repo.clone();
        sheet.busy = true;
        sheet.error = None;
        let task = self.config.multi_repo_task_path(&root, &branch);
        let navigation = self.env.windows.borrow().navigation;
        let launch_agent = self.config.default_action.agent().and_then(AgentId::parse);
        let operation = self.env.windows.borrow().update.operation();
        let work = cx.background_spawn({
            let task = task.clone();
            async move {
                let created =
                    chda_core::create_multi_repo_worktree(&task, &branch, &members, &note)
                        .map_err(|e| e.to_string())?;
                let guidance =
                    chda_core::write_task_guidance(&task, &branch, Some(&note), &created.members)
                        .err()
                        .map(|e| e.to_string());
                Ok::<_, String>((created, guidance))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let _operation = operation;
            let result = work.await;
            let _ = this.update_in(cx, |view, window, cx| {
                match result {
                    Ok((created, guidance)) => {
                        view.sheet = None;
                        let mut warnings = created.note_errors.clone();
                        warnings.extend(guidance.map(|e| format!("guidance files: {e}")));
                        if !warnings.is_empty() {
                            view.notify_repo(
                                format!("Created {}, but {}", task.display(), warnings.join("; ")),
                                Severity::Warning,
                                &task,
                                None,
                            );
                        }
                        for (repo, _) in &created.members {
                            view.refresh_repo(repo.clone(), cx);
                        }
                        view.after_task_created(
                            task,
                            created.members,
                            (true, launch_agent),
                            Some(navigation),
                            window,
                            cx,
                        );
                    }
                    Err(e) => {
                        if let Some(sheet) = &mut view.sheet {
                            sheet.error = Some(e);
                            sheet.busy = false;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Run each member's approved preparation; the task folder opens only
    /// after every one of them is opened or skipped (ADR 0018). Without
    /// preparation it opens now, unless the user moved on meanwhile.
    pub(super) fn after_task_created(
        &mut self,
        task: PathBuf,
        members: Vec<(PathBuf, PathBuf)>,
        launch: (bool, Option<AgentId>),
        navigation: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (open, agent) = launch;
        let jobs: Vec<(PathBuf, PathBuf, chda_config::PreparationPlan)> = members
            .into_iter()
            .filter_map(|(repo, path)| {
                let plan = self.config.repo_preparation.get(&repo).cloned()?;
                (!plan.is_empty()).then_some((repo, path, plan))
            })
            .collect();
        let foreground = navigation.is_none_or(|n| n == self.env.windows.borrow().navigation);
        if jobs.is_empty() {
            if open && foreground {
                self.expand_project(cx);
                match agent {
                    Some(agent) => self.run_agent(&task, agent, None, window, cx),
                    None => self.open_tab_at(Some(task), None, window, cx),
                }
            } else if open {
                self.notify_repo(
                    format!("Created {}; open it from Projects", task.display()),
                    Severity::Success,
                    &task,
                    None,
                );
            }
            return false;
        }
        let first = jobs[0].1.clone();
        for (repo, path, plan) in jobs {
            self.begin_preparation(
                repo,
                path,
                plan,
                (open, agent),
                false,
                Some(task.clone()),
                cx,
            );
        }
        if foreground && navigation.is_some() {
            self.show_preparation(first, window, cx);
        }
        cx.notify();
        true
    }

    /// Menu of a multi-repo project's root row or one of its task folders.
    pub(super) fn multi_repo_row_items(
        &self,
        root: &Path,
        row: &chda_core::WorktreeEntry,
    ) -> Vec<(String, MenuAction)> {
        let path = row.path.clone();
        let mut items = vec![(
            "Open terminal".to_owned(),
            MenuAction::OpenTerminal(path.clone()),
        )];
        items.extend(self.agent_launch_items(&path));
        if row.is_main {
            items.push((
                "New worktree...".into(),
                MenuAction::NewWorktree(root.to_path_buf()),
            ));
            items.push((
                "Edit repositories...".into(),
                MenuAction::EditMembers(root.to_path_buf()),
            ));
            return items;
        }
        let Some(branch) = row.branch.clone() else {
            return items;
        };
        items.push((
            "Edit note...".into(),
            MenuAction::EditNote {
                repo: root.to_path_buf(),
                branch: branch.clone(),
            },
        ));
        items.push(if self.task_candidates(root, row).is_empty() {
            (
                "Add repository...".into(),
                MenuAction::Unavailable(
                    "Every repository of this project is in this worktree".into(),
                ),
            )
        } else {
            (
                "Add repository...".into(),
                MenuAction::PickTaskMember {
                    task: path.clone(),
                    branch,
                },
            )
        });
        items.push((
            "Delete worktrees...".into(),
            MenuAction::DeleteTask {
                root: root.to_path_buf(),
                task: path,
                force: false,
            },
        ));
        items
    }

    /// Members of `root` that the task folder `row` does not hold yet.
    fn task_candidates(&self, root: &Path, row: &chda_core::WorktreeEntry) -> Vec<PathBuf> {
        self.multi_repo_members(root)
            .unwrap_or_default()
            .into_iter()
            .filter(|repo| {
                let path = chda_core::member_path(&row.path, repo);
                !row.members.contains(&path)
            })
            .collect()
    }

    /// The repositories "Add repository..." can put into `task`.
    pub(super) fn pick_task_member(
        &mut self,
        task: PathBuf,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .sidebar
            .read(cx)
            .model
            .multi_repo_task(&task)
            .map(|(r, w)| (r.path.clone(), w.clone()));
        let Some((root, row)) = found else {
            return;
        };
        let items = self
            .task_candidates(&root, &row)
            .into_iter()
            .map(|repo| {
                (
                    format!(
                        "Add {}",
                        repo.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    MenuAction::AddTaskMember {
                        task: task.clone(),
                        branch: branch.clone(),
                        repo,
                    },
                )
            })
            .collect();
        self.context_menu = Some(ContextMenu {
            position: window.mouse_position(),
            items,
        });
        cx.notify();
    }

    /// Create `branch` in `repo` inside the existing task folder, then run
    /// that repository's preparation like any new worktree.
    pub(super) fn add_task_member(
        &mut self,
        task: PathBuf,
        branch: String,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operation = self.env.windows.borrow().update.operation();
        // The task row's note is its members' shared description.
        let note = self
            .sidebar
            .read(cx)
            .model
            .multi_repo_task(&task)
            .and_then(|(_, row)| row.note.clone())
            .unwrap_or_default();
        let work = cx.background_spawn({
            let (task, repo) = (task.clone(), repo.clone());
            async move { chda_core::add_multi_repo_member(&task, &branch, &repo, &note) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let _operation = operation;
            let result = work.await;
            let _ = this.update_in(cx, |view, window, cx| {
                match result {
                    Ok(added) => {
                        let (message, severity) = if added.note_errors.is_empty() {
                            (
                                format!("Added {} to {}", repo.display(), task.display()),
                                Severity::Success,
                            )
                        } else {
                            (
                                format!(
                                    "Added {} to {}, but its note: {}",
                                    repo.display(),
                                    task.display(),
                                    added.note_errors.join("; ")
                                ),
                                Severity::Warning,
                            )
                        };
                        view.notify_repo(message, severity, &task, None);
                        view.refresh_repo(repo.clone(), cx);
                        view.after_task_created(
                            task,
                            added.members,
                            (false, None),
                            None,
                            window,
                            cx,
                        );
                    }
                    Err(e) => view.notify_repo(
                        format!("Could not add {}: {e}", repo.display()),
                        Severity::Error,
                        &task,
                        None,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Delete every member worktree and branch of a task folder, after a
    /// confirmation listing what would be lost, then the folder itself when
    /// only chda's files were left in it.
    pub(super) fn delete_task(
        &mut self,
        root: PathBuf,
        task: PathBuf,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = {
            let model = &self.sidebar.read(cx).model;
            model.multi_repo_task(&task).map(|(_, row)| {
                let members: Vec<(PathBuf, chda_core::WorktreeEntry)> = row
                    .members
                    .iter()
                    .filter_map(|m| {
                        model
                            .worktree_for_path(m)
                            .filter(|(_, w)| w.path == *m)
                            .map(|(r, w)| (r.path.clone(), w.clone()))
                    })
                    .collect();
                (row.clone(), members)
            })
        };
        let Some((row, members)) = found else {
            return;
        };
        if let Some((_, busy)) = members.iter().find(|(_, w)| w.busy.is_some()) {
            self.notify_repo(
                format!(
                    "{}: already {}",
                    busy.path.display(),
                    busy.busy.as_deref().unwrap_or_default()
                ),
                Severity::Info,
                &task,
                None,
            );
            cx.notify();
            return;
        }
        let panes: Vec<PaneId> = row
            .panes
            .iter()
            .chain(members.iter().flat_map(|(_, w)| w.panes.iter()))
            .copied()
            .collect();
        if !force {
            let branch = row.branch.clone().unwrap_or_default();
            let mut lines = Vec::new();
            for (repo, w) in &members {
                let name = repo.file_name().unwrap_or_default().to_string_lossy();
                let mut why: Vec<String> = chda_core::blockers(w)
                    .iter()
                    .map(|b| b.to_string())
                    .collect();
                if !w.is_merged() {
                    why.insert(0, "not merged".into());
                }
                lines.push(if why.is_empty() || w.safe_to_delete() {
                    format!("{name}: merged and clean")
                } else {
                    format!("{name}: {}", why.join(", "))
                });
            }
            lines.push(format!(
                "Deletes branch {branch} and its worktree in each repository, then {}.",
                task.display()
            ));
            lines.push(
                "Uncommitted changes are discarded. Other files in the folder are kept.".into(),
            );
            match panes.len() {
                0 => {}
                1 => lines.push("Closes the terminal open in it.".into()),
                n => lines.push(format!("Closes the {n} terminals open in it.")),
            }
            self.confirm = Some(ConfirmSheet {
                proceed: false,
                title: format!("Delete {branch} in {} repositories?", members.len()),
                lines,
                action: MenuAction::DeleteTask {
                    root,
                    task,
                    force: true,
                },
            });
            cx.notify();
            return;
        }
        self.close_panes(&panes, window, cx);
        self.sidebar.update(cx, |s, cx| {
            for (_, w) in &members {
                if let Some(w) = s.model.worktree_mut(&w.path) {
                    w.busy = Some("deleting".into());
                    w.error = None;
                }
            }
            if let Some(w) = s.model.worktree_mut(&task) {
                w.busy = Some("deleting".into());
            }
            cx.notify();
        });
        let operation = self.env.windows.borrow().update.operation();
        let work = cx.background_spawn({
            let (task, members) = (task.clone(), members.clone());
            async move {
                let mut errors = Vec::new();
                for (repo, w) in &members {
                    match chda_core::delete_worktree_and_branch(repo, w) {
                        Ok(()) => {
                            if let Err(e) = chda_core::purge_trash(repo) {
                                eprintln!("chda: emptying {}'s chda-trash: {e}", repo.display());
                            }
                        }
                        Err(e) => errors.push(format!(
                            "{}: {e}",
                            repo.file_name().unwrap_or_default().to_string_lossy()
                        )),
                    }
                }
                let kept = if errors.is_empty() {
                    chda_core::remove_task_folder(&task).map_err(|e| e.to_string())
                } else {
                    Ok(Vec::new())
                };
                (errors, kept)
            }
        });
        cx.spawn(async move |this, cx| {
            let _operation = operation;
            let (errors, kept) = work.await;
            let _ = this.update(cx, |view, cx| {
                let (message, severity) = match (&errors[..], kept) {
                    ([], Ok(kept)) if kept.is_empty() => {
                        (format!("Deleted {}", task.display()), Severity::Success)
                    }
                    ([], Ok(kept)) => (
                        format!(
                            "Deleted the worktrees; kept {} because it still has {}",
                            task.display(),
                            kept.join(", ")
                        ),
                        Severity::Warning,
                    ),
                    ([], Err(e)) => (
                        format!("Deleted the worktrees, but not {}: {e}", task.display()),
                        Severity::Warning,
                    ),
                    (errors, _) => (errors.join("; "), Severity::Error),
                };
                view.sidebar.update(cx, |s, cx| {
                    if let Some(w) = s.model.worktree_mut(&task) {
                        w.busy = None;
                        w.error = (severity == Severity::Error).then(|| message.clone());
                    }
                    for (_, m) in &members {
                        if let Some(w) = s.model.worktree_mut(&m.path) {
                            w.busy = None;
                        }
                    }
                    cx.notify();
                });
                view.notify_repo(message, severity, &task, None);
                for (repo, _) in &members {
                    view.refresh_repo(repo.clone(), cx);
                }
                view.refresh_repo(root, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Save a task folder's note as each member branch's description.
    pub(super) fn save_task_note(
        &mut self,
        root: &Path,
        branch: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let repos: Vec<PathBuf> = {
            let model = &self.sidebar.read(cx).model;
            model
                .repos
                .iter()
                .filter(|r| r.path == root)
                .flat_map(|r| r.worktrees.iter())
                .filter(|w| w.branch.as_deref() == Some(branch) && !w.is_main)
                .flat_map(|w| w.members.iter())
                .filter_map(|m| model.worktree_for_path(m).map(|(r, _)| r.path.clone()))
                .collect()
        };
        let mut errors = Vec::new();
        for repo in &repos {
            match chda_core::set_note(repo, branch, text) {
                Ok(()) => self.show_note(repo, branch, text, cx),
                Err(e) => errors.push(format!(
                    "{}: {e}",
                    repo.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
        self.show_note(root, branch, text, cx);
        let task = self
            .sidebar
            .read(cx)
            .model
            .repos
            .iter()
            .filter(|r| r.path == root)
            .flat_map(|r| r.worktrees.iter())
            .find(|w| w.branch.as_deref() == Some(branch) && !w.is_main)
            .cloned();
        if let Some(task) = task {
            self.rewrite_task_guidance(&task, cx);
        }
        for repo in repos {
            self.refresh_repo(repo, cx);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Register `root` as a multi-repo project of `members`, registering the
    /// members that are not in the sidebar yet into the same section.
    pub(super) fn register_multi_repo(
        &mut self,
        root: PathBuf,
        members: Vec<PathBuf>,
        section: Option<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        let section = section.unwrap_or_else(|| self.config.repo_section(&root).map(str::to_owned));
        // Recorded first, so the root's refresh derives its rows instead of
        // listing it as a folder.
        self.config.multi_repo_projects.insert(
            root.clone(),
            chda_config::MultiRepoProject {
                repos: members.clone(),
            },
        );
        for repo in std::iter::once(&root).chain(members.iter()) {
            let new = !self.config.repos.contains(repo);
            self.add_to_sidebar(repo.clone(), cx);
            if new {
                self.assign_repo_section(repo, section.as_deref(), false, cx);
            }
        }
        self.save_config();
        self.refresh_multi_repo(root.clone(), cx);
        self.reveal_added(&root, cx);
    }

    /// Stop treating `root` as a multi-repo project: a plain folder again.
    pub(super) fn forget_multi_repo(&mut self, root: &Path, cx: &mut Context<Self>) {
        if self.config.multi_repo_projects.remove(root).is_some() {
            self.save_config();
            self.refresh_repo(root.to_path_buf(), cx);
        }
    }

    /// Open the members sheet: for a project its members are checked, for a
    /// plain folder the repositories directly inside it.
    pub(super) fn open_members_sheet(
        &mut self,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .config
            .multi_repo_members(&root)
            .map(<[PathBuf]>::to_vec);
        let children = chda_core::child_repositories(&root);
        let checked: HashSet<PathBuf> = current
            .clone()
            .unwrap_or_else(|| children.clone())
            .into_iter()
            .collect();
        let mut repos: Vec<PathBuf> = current.unwrap_or_default();
        repos.extend(children);
        repos.extend(
            self.sidebar
                .read(cx)
                .model
                .repos
                .iter()
                .filter(|r| r.is_repository())
                .map(|r| r.path.clone()),
        );
        let mut seen = HashSet::new();
        repos.retain(|r| *r != root && seen.insert(r.clone()));
        let choices = repos
            .into_iter()
            .map(|r| {
                let on = checked.contains(&r);
                (r, on)
            })
            .collect();
        self.context_menu = None;
        self.members_sheet = Some(MembersSheet {
            root,
            choices,
            error: None,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn toggle_members_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(choice) = self
            .members_sheet
            .as_mut()
            .and_then(|s| s.choices.get_mut(index))
        {
            choice.1 = !choice.1;
            cx.notify();
        }
    }

    pub(super) fn save_members_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.members_sheet else {
            return;
        };
        let members: Vec<PathBuf> = sheet
            .choices
            .iter()
            .filter(|(_, on)| *on)
            .map(|(r, _)| r.clone())
            .collect();
        if members.is_empty() {
            sheet.error = Some("Pick at least one repository.".into());
            cx.notify();
            return;
        }
        let mut names = HashSet::new();
        if let Some(twin) = members
            .iter()
            .find(|m| !names.insert(m.file_name().map(ToOwned::to_owned)))
        {
            sheet.error = Some(format!(
                "Two repositories are named {}; a worktree folder can hold only one of them.",
                twin.file_name().unwrap_or_default().to_string_lossy()
            ));
            cx.notify();
            return;
        }
        let root = sheet.root.clone();
        self.members_sheet = None;
        self.register_multi_repo(root, members, None, cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_members_sheet(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.members_sheet.take().is_some() {
            self.restore_focus(window, cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn render_members_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.members_sheet.as_ref()?;
        let fg = hsla(self.settings.colors.foreground.unwrap_or_default());
        let bg = hsla(self.settings.colors.background.unwrap_or_default());
        let converting = !self.config.multi_repo_projects.contains_key(&sheet.root);
        let rows = sheet.choices.iter().enumerate().map(|(i, (repo, on))| {
            div()
                .id(ElementId::Name(format!("member-choice:{i}").into()))
                .debug_selector(move || format!("member-choice-{i}"))
                .flex()
                .flex_row()
                .gap_2()
                .items_center()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(fg.opacity(0.08)))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_members_choice(i, cx)))
                .child(check_box(*on, fg, bg))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            repo.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(fg.opacity(0.55))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(repo.display().to_string()),
                        ),
                )
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().text_color(fg.opacity(0.7)).child(format!(
                "{}  ·  worktrees of the checked repositories share one folder and one branch",
                sheet.root.display()
            )))
            .child(
                div()
                    .id("member-choices")
                    .max_h(px(280.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            );
        let actions = div()
            .flex()
            .gap_2()
            .justify_end()
            .pt_2()
            .child(
                div()
                    .id("members-cancel")
                    .debug_selector(|| "members-cancel".into())
                    .px_3()
                    .py_2()
                    .rounded_sm()
                    .bg(fg.opacity(0.08))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_members_sheet(window, cx);
                    }))
                    .child("Cancel"),
            )
            .child(
                div()
                    .id("members-save")
                    .debug_selector(|| "members-save".into())
                    .px_3()
                    .py_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(fg.opacity(0.45))
                    .bg(fg.opacity(0.12))
                    .cursor_pointer()
                    .hover(|s| s.bg(fg.opacity(0.2)))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.save_members_sheet(window, cx)),
                    )
                    .child(if converting {
                        "Use as multi-repo project"
                    } else {
                        "Save"
                    }),
            );
        Some(self.sheet_frame(
            if converting {
                "Use as multi-repo project".into()
            } else {
                "Repositories in this project".into()
            },
            body,
            Some(actions.into_any_element()),
            sheet.error.clone(),
            "Click to check   ·   Esc Cancel",
        ))
    }

    /// The repository list of the new worktree sheet of a multi-repo project.
    pub(super) fn render_member_choices(
        &self,
        choices: &[MemberChoice],
        branch: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = hsla(self.settings.colors.foreground.unwrap_or_default());
        let bg = hsla(self.settings.colors.background.unwrap_or_default());
        let selected = choices.iter().filter(|c| c.selected).count();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(format!("Repositories ({selected} of {})", choices.len())),
            )
            .children(choices.iter().enumerate().map(|(i, choice)| {
                div()
                    .id(ElementId::Name(format!("task-member:{i}").into()))
                    .debug_selector(move || format!("task-member-{i}"))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(fg.opacity(0.08)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_member_choice(i, cx)))
                    .child(check_box(choice.selected, fg, bg))
                    .child(div().flex_1().min_w_0().child(choice.name()))
                    .child(div().text_xs().text_color(fg.opacity(0.6)).child(
                        if choice.has_branch(branch) {
                            format!("existing branch {branch}")
                        } else {
                            "new branch from HEAD".into()
                        },
                    ))
            }))
            .into_any_element()
    }
}

/// A checkbox drawn with text so it needs no icon font: filled with a
/// check mark when on, an empty box when off.
fn check_box(on: bool, fg: Hsla, bg: Hsla) -> gpui::Div {
    div()
        .flex_shrink_0()
        .w(px(14.0))
        .h(px(14.0))
        .rounded_sm()
        .border_1()
        .border_color(fg.opacity(if on { 0.9 } else { 0.45 }))
        .when(on, |d| d.bg(fg.opacity(0.85)))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(bg)
        .child(if on { "\u{2713}" } else { " " })
}
