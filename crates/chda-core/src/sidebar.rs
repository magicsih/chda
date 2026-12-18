//! Sidebar model: repositories, their worktrees, and the agents running in
//! them. Pure data; refreshers and the UI feed it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Agent activity in one worktree, as the status board shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AgentStatus {
    #[default]
    Idle,
    Working,
    /// The agent asked the user something (permission, approval).
    WaitingInput,
    /// The agent finished and the output has not been looked at yet.
    Review,
}

impl AgentStatus {
    /// How much a status needs the user, for picking the most urgent one.
    pub fn urgency(self) -> u8 {
        match self {
            AgentStatus::Idle => 0,
            AgentStatus::Review => 1,
            AgentStatus::Working => 2,
            AgentStatus::WaitingInput => 3,
        }
    }
}

/// Counts shown as git badges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GitBadges {
    pub changed: usize,
    pub staged: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    /// A merge, rebase, ... stopped half way.
    pub operation: Option<&'static str>,
}

impl GitBadges {
    pub fn dirty_count(&self) -> usize {
        self.changed + self.staged + self.untracked + self.conflicted
    }
}

/// Pull request state for a worktree's branch, from `gh`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrInfo {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    pub checks: CheckState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    /// No checks reported.
    None,
    Pending,
    Success,
    Failure,
}

/// How much a worktree changed against the branch it started from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffSummary {
    /// The base branch, e.g. `origin/main`.
    pub base: String,
    /// The commit the worktree's branch started from on `base`.
    pub merge_base: String,
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

/// A past agent session that can be resumed in this worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub agent: String,
    pub id: String,
    pub started_at: u64,
    /// When the session's last message was written.
    pub last_active_at: u64,
    pub snippet: String,
    pub message_count: usize,
    /// Tokens used, per model; empty when the transcript has none.
    pub usage: chda_agents::Usage,
}

/// How long ago `then` was, for compact lists: `now`, `3m`, `2h`,
/// `yesterday`, `5d`. Both in milliseconds since the epoch.
pub fn relative_age(now: u64, then: u64) -> String {
    const MINUTE: u64 = 60_000;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    let ago = now.saturating_sub(then);
    match ago {
        _ if ago < MINUTE => "now".into(),
        _ if ago < HOUR => format!("{}m", ago / MINUTE),
        _ if ago < DAY => format!("{}h", ago / HOUR),
        _ if ago < 2 * DAY => "yesterday".into(),
        _ => format!("{}d", ago / DAY),
    }
}

/// Time since terminal activity, rather than agent progress. Zero is unknown.
pub fn activity_age(now: u64, then: u64) -> String {
    if then == 0 {
        return "\u{2014}".into();
    }
    let seconds = now.saturating_sub(then) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// A quiet Sessions age: recent or unknown activity and working agents
/// leave the fixed-width age slot empty.
pub fn session_activity_age(status: Option<AgentStatus>, now: u64, then: u64) -> String {
    if status == Some(AgentStatus::Working) || then == 0 || now.saturating_sub(then) < 60_000 {
        String::new()
    } else {
        activity_age(now, then)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub is_main: bool,
    pub badges: GitBadges,
    /// Changes against the default branch; `None` for the main worktree.
    pub diff: Option<DiffSummary>,
    pub pr: Option<PrInfo>,
    /// The branch's commits are in the default branch, by ancestry or by
    /// patch content (squash or rebase merge).
    pub merged: bool,
    /// Agent status per agent id.
    pub agents: BTreeMap<String, AgentStatus>,
    /// Most recently active first.
    pub sessions: Vec<SessionEntry>,
    /// Milliseconds since the epoch of the last agent event or session.
    pub last_activity: u64,
    pub previous_activity: Option<u64>,
    /// Panes whose cwd is inside this worktree.
    pub panes: Vec<crate::PaneId>,
    /// The folder was deleted outside git; only pruning makes sense.
    pub missing: bool,
    /// An operation is running on it, e.g. "deleting"; others are refused.
    pub busy: Option<String>,
    /// The last operation on it failed with this message.
    pub error: Option<String>,
    /// What the branch is for (`branch.<name>.description`); first line is
    /// the title.
    pub note: Option<String>,
    /// A multi-repo worktree's member worktrees, in project order; empty for
    /// every other row.
    pub members: Vec<PathBuf>,
}

impl WorktreeEntry {
    /// Merged by git, or the branch's pull request was merged (covers squash
    /// merges on a machine whose default branch is stale).
    pub fn is_merged(&self) -> bool {
        self.merged
            || self
                .pr
                .as_ref()
                .is_some_and(|pr| pr.state == PrState::Merged)
    }

    /// Merged, clean and not the main worktree: safe to remove.
    pub fn safe_to_delete(&self) -> bool {
        !self.is_main
            && self.is_merged()
            && self.badges.dirty_count() == 0
            && self.badges.ahead.unwrap_or(0) == 0
    }

    /// The note's first non-empty line.
    pub fn note_title(&self) -> Option<&str> {
        self.note
            .as_deref()?
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
    }

    /// The most urgent agent status across agents.
    pub fn status(&self) -> AgentStatus {
        self.agents
            .values()
            .copied()
            .max_by_key(|s| s.urgency())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoEntry {
    /// Main worktree path; doubles as the identifier.
    pub path: PathBuf,
    pub name: String,
    /// Main worktree first, then by last activity.
    pub worktrees: Vec<WorktreeEntry>,
    pub collapsed: bool,
    /// Last refresh failed with this message.
    pub error: Option<String>,
    /// Why this repository has no pull request badges, e.g. the forge host
    /// is not logged in.
    pub pr_hint: Option<String>,
    /// A plain folder, not a git repository: one row for the folder itself
    /// and no git actions.
    pub folder: bool,
    /// Archived repository: hidden from the main Projects list and shown in the Archived section.
    pub archived: bool,
    /// A multi-repo project: its member repositories. Its rows are the root
    /// folder and one task folder per branch the members share.
    pub members: Option<Vec<PathBuf>>,
}

impl RepoEntry {
    /// A multi-repo project rather than a repository or plain folder.
    pub fn is_multi_repo(&self) -> bool {
        self.members.is_some()
    }

    /// A repository with git worktrees, branches and badges.
    pub fn is_repository(&self) -> bool {
        !self.folder && self.members.is_none()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sidebar {
    pub repos: Vec<RepoEntry>,
    pub visible: bool,
    /// The Sessions list: agent panes and other tabs, see [`crate::session_rows`].
    pub sessions: Vec<crate::SessionRow>,
}

impl Sidebar {
    pub fn new() -> Self {
        Self {
            visible: true,
            ..Default::default()
        }
    }

    pub fn add_repo(&mut self, path: PathBuf) -> bool {
        if self.repos.iter().any(|r| r.path == path) {
            return false;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.repos.push(RepoEntry {
            path,
            name,
            ..Default::default()
        });
        true
    }

    pub fn remove_repo(&mut self, path: &Path) -> bool {
        let before = self.repos.len();
        self.repos.retain(|r| r.path != path);
        self.repos.len() != before
    }

    /// Move the repository `from` to where `to` is: before it when moving
    /// up, after it when moving down. Display order only.
    pub fn move_repo(&mut self, from: &Path, to: &Path) -> bool {
        let (Some(f), Some(t)) = (
            self.repos.iter().position(|r| r.path == from),
            self.repos.iter().position(|r| r.path == to),
        ) else {
            return false;
        };
        if f == t {
            return false;
        }
        let repo = self.repos.remove(f);
        self.repos.insert(t, repo);
        true
    }

    /// Put the repositories in the order of `order` (the config's list);
    /// ones it does not name keep their relative order at the end.
    pub fn order_repos(&mut self, order: &[PathBuf]) {
        self.repos.sort_by_key(|r| {
            order
                .iter()
                .position(|p| *p == r.path)
                .unwrap_or(usize::MAX)
        });
    }

    pub fn repo_mut(&mut self, path: &Path) -> Option<&mut RepoEntry> {
        self.repos.iter_mut().find(|r| r.path == path)
    }

    /// Compare two projects alphabetically by displayed name deterministically:
    /// case-insensitive name first, then case-sensitive name, then path.
    pub fn compare_projects_alphabetical(a: &RepoEntry, b: &RepoEntry) -> std::cmp::Ordering {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    }

    /// Compare two sessions alphabetically by displayed title deterministically:
    /// case-insensitive title first, then case-sensitive title, then pane index, then key.
    pub fn compare_sessions_alphabetical(
        a: &crate::SessionRow,
        b: &crate::SessionRow,
    ) -> std::cmp::Ordering {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.pane_index.cmp(&b.pane_index))
            .then_with(|| a.key.cmp(&b.key))
    }

    /// Compare two sessions by creation time (newest first).
    pub fn compare_sessions_creation(
        a: &crate::SessionRow,
        b: &crate::SessionRow,
    ) -> std::cmp::Ordering {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.key.cmp(&b.key))
    }

    /// Sort sessions in place according to the given mode.
    pub fn sort_sessions(sessions: &mut [crate::SessionRow], mode: chda_config::SessionSortMode) {
        match mode {
            chda_config::SessionSortMode::Custom => {}
            chda_config::SessionSortMode::Alphabetical => {
                sessions.sort_by(Self::compare_sessions_alphabetical);
            }
            chda_config::SessionSortMode::Creation => {
                sessions.sort_by(Self::compare_sessions_creation);
            }
        }
    }

    /// Order indices into `repos` according to sort mode and the sessions-first toggle:
    /// - If `sessions_first`: projects with open sessions are placed first, sorted alphabetically.
    ///   The remaining projects follow `mode` (`Alphabetical` or `Custom`).
    /// - If not `sessions_first`: all projects follow `mode`.
    ///
    /// In `Custom` mode, the base order is the given order (preserving saved drag-and-drop order).
    pub fn order_project_indices<F>(
        repos: &[RepoEntry],
        mode: chda_config::ProjectSortMode,
        sessions_first: bool,
        has_open_sessions: F,
    ) -> Vec<usize>
    where
        F: Fn(&RepoEntry) -> bool,
    {
        let indices: Vec<usize> = (0..repos.len()).collect();
        if !sessions_first {
            match mode {
                chda_config::ProjectSortMode::Custom => indices,
                chda_config::ProjectSortMode::Alphabetical => {
                    let mut sorted = indices;
                    sorted.sort_by(|&i, &j| {
                        Self::compare_projects_alphabetical(&repos[i], &repos[j])
                    });
                    sorted
                }
            }
        } else {
            let (mut with_sessions, mut without_sessions): (Vec<usize>, Vec<usize>) = indices
                .into_iter()
                .partition(|&i| has_open_sessions(&repos[i]));

            with_sessions
                .sort_by(|&i, &j| Self::compare_projects_alphabetical(&repos[i], &repos[j]));

            if mode == chda_config::ProjectSortMode::Alphabetical {
                without_sessions
                    .sort_by(|&i, &j| Self::compare_projects_alphabetical(&repos[i], &repos[j]));
            }

            with_sessions.extend(without_sessions);
            with_sessions
        }
    }

    /// Replace a repository's worktree list, keeping agent and session state
    /// for worktrees that still exist.
    pub fn set_worktrees(&mut self, repo: &Path, worktrees: Vec<WorktreeEntry>) {
        let Some(entry) = self.repo_mut(repo) else {
            return;
        };
        let old = std::mem::take(&mut entry.worktrees);
        entry.worktrees = worktrees
            .into_iter()
            .map(|mut w| {
                if let Some(prev) = old.iter().find(|o| o.path == w.path) {
                    w.agents = prev.agents.clone();
                    w.sessions = prev.sessions.clone();
                    w.last_activity = prev.last_activity;
                    w.panes = prev.panes.clone();
                    w.pr = prev.pr.clone();
                    w.busy = prev.busy.clone();
                    w.error = prev.error.clone();
                }
                w
            })
            .collect();
        entry.error = None;
        entry.folder = false;
        entry.members = None;
        sort_worktrees(&mut entry.worktrees);
    }

    /// Show `root` as a multi-repo project of `members`: the root row, then
    /// one row per task folder found in the members' worktree lists (see
    /// [`Self::multi_repo_rows`]), keeping agent and session state.
    pub fn set_multi_repo(
        &mut self,
        root: &Path,
        members: Vec<PathBuf>,
        task_path: impl Fn(&str) -> PathBuf,
    ) {
        let rows = self.multi_repo_rows(root, &members, task_path);
        self.set_worktrees(root, rows);
        if let Some(entry) = self.repo_mut(root) {
            entry.members = Some(members);
        }
    }

    /// The rows of a multi-repo project: its root folder, then each task
    /// folder. A member worktree on branch `b` belongs to the task folder
    /// `task_path(b)` when it sits there under its repository's folder name,
    /// so tasks need no state of their own and follow changes made outside
    /// chda.
    pub fn multi_repo_rows(
        &self,
        root: &Path,
        members: &[PathBuf],
        task_path: impl Fn(&str) -> PathBuf,
    ) -> Vec<WorktreeEntry> {
        let mut rows = vec![WorktreeEntry {
            path: root.to_path_buf(),
            is_main: true,
            ..Default::default()
        }];
        for member in members {
            let Some(repo) = self
                .repos
                .iter()
                .find(|r| &r.path == member && r.is_repository())
            else {
                continue;
            };
            let Some(name) = member.file_name() else {
                continue;
            };
            for w in repo.worktrees.iter().filter(|w| !w.is_main) {
                let Some(branch) = &w.branch else {
                    continue;
                };
                let task = task_path(branch);
                if w.path != task.join(name) {
                    continue;
                }
                let index = match rows.iter().position(|r| r.path == task) {
                    Some(i) => i,
                    None => {
                        rows.push(WorktreeEntry {
                            path: task,
                            branch: Some(branch.clone()),
                            ..Default::default()
                        });
                        rows.len() - 1
                    }
                };
                let row = &mut rows[index];
                row.members.push(w.path.clone());
                if row.note.is_none() {
                    row.note = w.note.clone();
                }
            }
        }
        rows
    }

    /// Multi-repo projects that group the repository at `repo`.
    pub fn projects_of_member(&self, repo: &Path) -> Vec<PathBuf> {
        self.repos
            .iter()
            .filter(|r| {
                r.members
                    .as_ref()
                    .is_some_and(|m| m.iter().any(|p| p == repo))
            })
            .map(|r| r.path.clone())
            .collect()
    }

    /// The multi-repo worktree whose task folder is exactly `path`.
    pub fn multi_repo_task(&self, path: &Path) -> Option<(&RepoEntry, &WorktreeEntry)> {
        self.repos
            .iter()
            .filter(|r| r.is_multi_repo())
            .flat_map(|r| r.worktrees.iter().map(move |w| (r, w)))
            .find(|(_, w)| !w.is_main && w.path == path)
    }

    /// Show `path` as a plain folder: a single row for the folder itself,
    /// keeping its agent and session state.
    pub fn set_folder(&mut self, path: &Path) {
        let row = WorktreeEntry {
            path: path.to_path_buf(),
            is_main: true,
            ..Default::default()
        };
        self.set_worktrees(path, vec![row]);
        if let Some(entry) = self.repo_mut(path) {
            entry.folder = true;
        }
    }

    /// Whether `path` was added as a plain folder.
    pub fn is_folder(&self, path: &Path) -> bool {
        self.repos.iter().any(|r| r.path == path && r.folder)
    }

    /// The worktree at exactly `path`.
    pub fn worktree_mut(&mut self, path: &Path) -> Option<&mut WorktreeEntry> {
        self.repos
            .iter_mut()
            .flat_map(|r| r.worktrees.iter_mut())
            .find(|w| w.path == path)
    }

    /// Drop a worktree from its repository's list until the next refresh.
    pub fn remove_worktree(&mut self, path: &Path) {
        for repo in &mut self.repos {
            repo.worktrees.retain(|w| w.path != path);
        }
    }

    /// The worktree that has `branch` checked out in the repository at
    /// `repo`; `None` when the repository or the worktree is gone.
    pub fn branch_worktree(
        &self,
        repo: &Path,
        branch: &str,
    ) -> Option<(&RepoEntry, &WorktreeEntry)> {
        let r = self
            .repos
            .iter()
            .find(|r| r.path == repo && r.is_repository())?;
        let w = r
            .worktrees
            .iter()
            .find(|w| w.branch.as_deref() == Some(branch))?;
        Some((r, w))
    }

    /// The worktree whose path contains `cwd`, longest match wins.
    pub fn worktree_for_path(&self, cwd: &Path) -> Option<(&RepoEntry, &WorktreeEntry)> {
        self.repos
            .iter()
            .flat_map(|r| r.worktrees.iter().map(move |w| (r, w)))
            .filter(|(_, w)| cwd.starts_with(&w.path))
            .max_by_key(|(_, w)| w.path.as_os_str().len())
    }

    fn worktree_mut_for_path(&mut self, cwd: &Path) -> Option<&mut WorktreeEntry> {
        let best = self
            .repos
            .iter()
            .enumerate()
            .flat_map(|(ri, r)| {
                r.worktrees
                    .iter()
                    .enumerate()
                    .map(move |(wi, w)| (ri, wi, w))
            })
            .filter(|(_, _, w)| cwd.starts_with(&w.path))
            .max_by_key(|(_, _, w)| w.path.as_os_str().len())
            .map(|(ri, wi, _)| (ri, wi));
        let (ri, wi) = best?;
        Some(&mut self.repos[ri].worktrees[wi])
    }

    /// Apply an agent event for the worktree containing `cwd`. Returns the
    /// worktree path and new status when something changed.
    pub fn apply_agent_event(
        &mut self,
        agent: &str,
        cwd: &Path,
        event: AgentEvent,
        timestamp: u64,
    ) -> Option<(PathBuf, AgentStatus)> {
        let w = self.worktree_mut_for_path(cwd)?;
        let current = w.agents.get(agent).copied().unwrap_or_default();
        let next = match (current, event) {
            (_, AgentEvent::SessionStart) => AgentStatus::Idle,
            (AgentStatus::Review, AgentEvent::Idle) => AgentStatus::Review,
            (_, AgentEvent::Idle) => AgentStatus::Idle,
            (_, AgentEvent::PromptSubmitted) => AgentStatus::Working,
            (_, AgentEvent::WaitingInput) => AgentStatus::WaitingInput,
            (_, AgentEvent::Stopped) => AgentStatus::Review,
            (_, AgentEvent::SessionEnd) => AgentStatus::Idle,
        };
        w.agents.insert(agent.to_owned(), next);
        w.last_activity = w.last_activity.max(timestamp);
        let path = w.path.clone();
        Some((path, next))
    }

    /// The user looked at a worktree's terminal: a finished turn is reviewed.
    pub fn mark_reviewed(&mut self, cwd: &Path) -> bool {
        let Some(w) = self.worktree_mut_for_path(cwd) else {
            return false;
        };
        let mut changed = false;
        for status in w.agents.values_mut() {
            if *status == AgentStatus::Review {
                *status = AgentStatus::Idle;
                changed = true;
            }
        }
        changed
    }

    /// Attach sessions to the worktrees that contain their cwd.
    pub fn set_sessions(&mut self, sessions: &[(PathBuf, SessionEntry)]) {
        for repo in &mut self.repos {
            for w in &mut repo.worktrees {
                w.sessions.clear();
            }
        }
        for (cwd, session) in sessions {
            if let Some(w) = self.worktree_mut_for_path(cwd) {
                w.last_activity = w.last_activity.max(session.last_active_at);
                w.sessions.push(session.clone());
            }
        }
        for repo in &mut self.repos {
            for w in &mut repo.worktrees {
                w.sessions
                    .sort_by_key(|s| std::cmp::Reverse(s.last_active_at));
            }
        }
    }

    /// Record which panes live in which worktree.
    pub fn set_panes(&mut self, panes: &[(crate::PaneId, PathBuf)]) {
        for repo in &mut self.repos {
            for w in &mut repo.worktrees {
                w.panes.clear();
            }
        }
        for (pane, cwd) in panes {
            if let Some(w) = self.worktree_mut_for_path(cwd) {
                w.panes.push(*pane);
            }
        }
    }

    /// Store pull request info for a worktree's branch.
    pub fn set_pr(&mut self, worktree: &Path, pr: Option<PrInfo>) -> bool {
        match self.worktree_mut_for_path(worktree) {
            Some(w) if w.path == worktree => {
                let changed = w.pr != pr;
                w.pr = pr;
                changed
            }
            _ => false,
        }
    }

    /// Worktrees where an agent is waiting for the user.
    pub fn waiting(&self) -> Vec<&WorktreeEntry> {
        self.repos
            .iter()
            .flat_map(|r| r.worktrees.iter())
            .filter(|w| w.status() == AgentStatus::WaitingInput)
            .collect()
    }
}

fn sort_worktrees(worktrees: &mut [WorktreeEntry]) {
    worktrees.sort_by(|a, b| {
        b.is_main
            .cmp(&a.is_main)
            .then_with(|| match (&a.branch, &b.branch) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// Agent lifecycle events, as the hook receiver reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    Idle,
    SessionStart,
    PromptSubmitted,
    WaitingInput,
    Stopped,
    SessionEnd,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ages_wait_a_minute_and_hide_while_working() {
        for status in [
            None,
            Some(AgentStatus::Idle),
            Some(AgentStatus::Review),
            Some(AgentStatus::WaitingInput),
        ] {
            for (delta, expected) in [
                (0, ""),
                (59_999, ""),
                (60_000, "1m"),
                (120_000, "2m"),
                (3_600_000, "1h"),
            ] {
                assert_eq!(session_activity_age(status, 1_000 + delta, 1_000), expected);
            }
            assert_eq!(session_activity_age(status, 100_000, 0), "");
            assert_eq!(session_activity_age(status, 100_000, 200_000), "");
        }
        assert_eq!(
            session_activity_age(Some(AgentStatus::Working), 3_601_000, 1_000),
            ""
        );
    }

    #[test]
    fn terminal_activity_ages_cover_boundaries_and_unknown_times() {
        let then = 1000;
        for (delta, expected) in [
            (0, "0s"),
            (999, "0s"),
            (1000, "1s"),
            (59999, "59s"),
            (60000, "1m"),
            (3599999, "59m"),
            (3600000, "1h"),
            (86399999, "23h"),
            (86400000, "1d"),
            (172800000, "2d"),
        ] {
            assert_eq!(activity_age(then + delta, then), expected);
        }
        assert_eq!(activity_age(1000, 0), "\u{2014}");
        assert_eq!(activity_age(1000, 2000), "0s");
    }

    #[test]
    fn merged_pull_request_counts_as_merged() {
        let mut w = WorktreeEntry {
            branch: Some("feat".into()),
            ..Default::default()
        };
        assert!(!w.is_merged());
        w.pr = Some(PrInfo {
            number: 7,
            url: String::new(),
            state: PrState::Merged,
            checks: CheckState::None,
        });
        assert!(w.is_merged());
        assert!(w.safe_to_delete());
        w.badges.ahead = Some(1);
        assert!(!w.safe_to_delete());
    }

    fn wt(path: &str, branch: &str, is_main: bool) -> WorktreeEntry {
        WorktreeEntry {
            path: PathBuf::from(path),
            branch: Some(branch.into()),
            is_main,
            ..Default::default()
        }
    }

    #[test]
    fn project_order_breaks_branch_ties_by_path_and_puts_detached_rows_last() {
        let mut rows = vec![
            wt("/b", "same", false),
            wt("/a", "same", false),
            wt("/main", "zzz", true),
            WorktreeEntry {
                path: "/detached-b".into(),
                ..Default::default()
            },
            WorktreeEntry {
                path: "/detached-a".into(),
                ..Default::default()
            },
        ];
        sort_worktrees(&mut rows);
        assert_eq!(
            rows.iter()
                .map(|w| w.path.to_str().unwrap())
                .collect::<Vec<_>>(),
            ["/main", "/a", "/b", "/detached-a", "/detached-b"]
        );
    }

    #[test]
    fn project_rows_keep_main_and_name_order_during_background_activity() {
        let mut sidebar = Sidebar::new();
        let repo = Path::new("/project");
        sidebar.add_repo(repo.to_path_buf());
        let rows = vec![
            wt("/z", "z", false),
            wt("/project", "main", true),
            wt("/a", "a", false),
        ];
        sidebar.set_worktrees(repo, rows.clone());
        let paths = |s: &Sidebar| {
            s.repos[0]
                .worktrees
                .iter()
                .map(|w| w.path.clone())
                .collect::<Vec<_>>()
        };
        let expected = vec![
            PathBuf::from("/project"),
            PathBuf::from("/a"),
            PathBuf::from("/z"),
        ];
        sidebar.apply_agent_event("claude", Path::new("/z"), AgentEvent::PromptSubmitted, 100);
        assert_eq!(
            paths(&sidebar),
            expected,
            "a background hook moved a PROJECT row"
        );
        sidebar.set_sessions(&[(
            PathBuf::from("/z"),
            SessionEntry {
                agent: "claude".into(),
                id: "late".into(),
                last_active_at: 200,
                started_at: 0,
                snippet: String::new(),
                message_count: 0,
                usage: Default::default(),
            },
        )]);
        assert_eq!(
            paths(&sidebar),
            expected,
            "transcript indexing moved a PROJECT row"
        );
        sidebar.set_worktrees(repo, rows);
        assert_eq!(paths(&sidebar), expected, "Git refresh moved a PROJECT row");
    }

    #[test]
    fn agent_events_drive_status_and_sorting() {
        let mut sb = Sidebar::new();
        assert!(sb.add_repo("/src/app".into()));
        assert!(!sb.add_repo("/src/app".into()));
        sb.set_worktrees(
            Path::new("/src/app"),
            vec![
                wt("/src/app.worktrees/b", "b", false),
                wt("/src/app", "main", true),
                wt("/src/app.worktrees/a", "a", false),
            ],
        );
        let branches = |sb: &Sidebar| -> Vec<String> {
            sb.repos[0]
                .worktrees
                .iter()
                .map(|w| w.branch.clone().unwrap())
                .collect()
        };
        assert_eq!(branches(&sb), vec!["main", "a", "b"]);

        let r = sb.apply_agent_event(
            "claude",
            Path::new("/src/app.worktrees/b/src"),
            AgentEvent::SessionStart,
            10,
        );
        assert_eq!(
            r,
            Some((PathBuf::from("/src/app.worktrees/b"), AgentStatus::Idle))
        );
        assert_eq!(branches(&sb), vec!["main", "a", "b"]);
        sb.apply_agent_event(
            "claude",
            Path::new("/src/app.worktrees/b"),
            AgentEvent::WaitingInput,
            11,
        );
        assert_eq!(sb.waiting().len(), 1);
        sb.apply_agent_event(
            "claude",
            Path::new("/src/app.worktrees/b"),
            AgentEvent::Stopped,
            12,
        );
        let (_, w) = sb
            .worktree_for_path(Path::new("/src/app.worktrees/b"))
            .unwrap();
        assert_eq!(w.status(), AgentStatus::Review);
        assert!(sb.mark_reviewed(Path::new("/src/app.worktrees/b/x")));
        assert_eq!(
            sb.worktree_for_path(Path::new("/src/app.worktrees/b"))
                .unwrap()
                .1
                .status(),
            AgentStatus::Idle
        );
        assert_eq!(
            sb.apply_agent_event("claude", Path::new("/elsewhere"), AgentEvent::Stopped, 1),
            None
        );

        // Refresh keeps agent state and sessions for surviving worktrees.
        sb.set_sessions(&[(
            PathBuf::from("/src/app.worktrees/a"),
            SessionEntry {
                agent: "codex".into(),
                id: "s".into(),
                started_at: 50,
                last_active_at: 60,
                snippet: "hi".into(),
                message_count: 1,
                usage: Default::default(),
            },
        )]);
        assert_eq!(branches(&sb), vec!["main", "a", "b"]);
        sb.set_worktrees(
            Path::new("/src/app"),
            vec![
                wt("/src/app", "main", true),
                wt("/src/app.worktrees/a", "a", false),
            ],
        );
        assert_eq!(sb.repos[0].worktrees[1].sessions.len(), 1);
        assert_eq!(branches(&sb), vec!["main", "a"]);
        assert!(sb.remove_repo(Path::new("/src/app")));
        assert!(sb.repos.is_empty());
    }

    #[test]
    fn sessions_sort_by_last_message_and_show_their_age() {
        let mut sb = Sidebar::new();
        sb.add_repo(PathBuf::from("/src/app"));
        sb.set_worktrees(Path::new("/src/app"), vec![wt("/src/app", "main", true)]);
        let session = |id: &str, started_at, last_active_at| {
            (
                PathBuf::from("/src/app"),
                SessionEntry {
                    agent: "claude".into(),
                    id: id.into(),
                    started_at,
                    last_active_at,
                    snippet: String::new(),
                    message_count: 1,
                    usage: Default::default(),
                },
            )
        };
        // Started first but talked to last: listed first.
        sb.set_sessions(&[session("new", 20, 30), session("old", 10, 40)]);
        let ids: Vec<&str> = sb.repos[0].worktrees[0]
            .sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, vec!["old", "new"]);
        assert_eq!(sb.repos[0].worktrees[0].last_activity, 40);

        let now = 10 * 24 * 3_600_000;
        let ages: Vec<String> = [
            0,
            30_000,
            3 * 60_000,
            2 * 3_600_000,
            30 * 3_600_000,
            5 * 86_400_000,
        ]
        .iter()
        .map(|ago| relative_age(now, now - ago))
        .collect();
        assert_eq!(ages, vec!["now", "now", "3m", "2h", "yesterday", "5d"]);
    }

    #[test]
    fn branch_worktrees_resolve_within_their_own_repository() {
        let mut s = Sidebar::new();
        s.add_repo("/src/a".into());
        s.add_repo("/src/b".into());
        s.set_worktrees(
            Path::new("/src/a"),
            vec![
                wt("/src/a", "main", true),
                wt("/src/a.wt/x", "feat/x", false),
            ],
        );
        s.set_worktrees(Path::new("/src/b"), vec![wt("/src/b", "main", true)]);
        let path = |repo: &str, branch: &str| {
            s.branch_worktree(Path::new(repo), branch)
                .map(|(_, w)| w.path.clone())
        };
        assert_eq!(path("/src/a", "main"), Some(PathBuf::from("/src/a")));
        assert_eq!(path("/src/b", "main"), Some(PathBuf::from("/src/b")));
        assert_eq!(path("/src/a", "feat/x"), Some(PathBuf::from("/src/a.wt/x")));
        assert_eq!(path("/src/b", "feat/x"), None, "never another repository's");
        assert_eq!(path("/src/gone", "main"), None);
    }

    #[test]
    fn repositories_move_before_or_after_their_target_and_follow_the_config() {
        let mut s = Sidebar::new();
        for r in ["/a", "/b", "/c", "/d"] {
            s.add_repo(r.into());
        }
        let order =
            |s: &Sidebar| -> Vec<String> { s.repos.iter().map(|r| r.name.clone()).collect() };
        s.repo_mut(Path::new("/a")).unwrap().collapsed = true;
        assert!(
            s.move_repo(Path::new("/a"), Path::new("/c")),
            "down: after the target"
        );
        assert_eq!(order(&s), ["b", "c", "a", "d"]);
        assert!(s.repos[2].collapsed, "the group keeps its state");
        assert!(
            s.move_repo(Path::new("/d"), Path::new("/b")),
            "up: before the target"
        );
        assert_eq!(order(&s), ["d", "b", "c", "a"]);
        assert!(!s.move_repo(Path::new("/d"), Path::new("/d")));
        assert!(!s.move_repo(Path::new("/gone"), Path::new("/d")));
        s.order_repos(&["/c".into(), "/a".into()]);
        assert_eq!(order(&s), ["c", "a", "d", "b"]);
    }

    #[test]
    fn project_sorting_modes_and_sessions_first() {
        let mut s = Sidebar::new();
        // Setup projects in a custom order: Zebra, alpha, Alpha (different path), beta
        s.repos = vec![
            RepoEntry {
                path: PathBuf::from("/work/zebra"),
                name: "Zebra".into(),
                ..Default::default()
            },
            RepoEntry {
                path: PathBuf::from("/work/alpha-lower"),
                name: "alpha".into(),
                ..Default::default()
            },
            RepoEntry {
                path: PathBuf::from("/work/alpha-upper"),
                name: "Alpha".into(),
                ..Default::default()
            },
            RepoEntry {
                path: PathBuf::from("/work/beta"),
                name: "beta".into(),
                ..Default::default()
            },
        ];

        // 1. Custom mode without sessions first
        let custom_order = Sidebar::order_project_indices(
            &s.repos,
            chda_config::ProjectSortMode::Custom,
            false,
            |_| false,
        );
        assert_eq!(custom_order, vec![0, 1, 2, 3]);

        // 2. Alphabetical mode without sessions first (deterministic equal name handling)
        let alpha_order = Sidebar::order_project_indices(
            &s.repos,
            chda_config::ProjectSortMode::Alphabetical,
            false,
            |_| false,
        );
        // "alpha" and "Alpha" are lowercased to "alpha", then compared case-sensitively ('A' < 'a') -> index 2 (Alpha) before index 1 (alpha)
        // followed by beta (3), Zebra (0)
        assert_eq!(alpha_order, vec![2, 1, 3, 0]);

        // 3. Sessions first with Custom mode: say "beta" and "Zebra" have sessions
        let has_sessions = |r: &RepoEntry| r.name == "beta" || r.name == "Zebra";
        let sessions_custom = Sidebar::order_project_indices(
            &s.repos,
            chda_config::ProjectSortMode::Custom,
            true,
            has_sessions,
        );
        // Promoted: beta (3) and Zebra (0) sorted alphabetically -> [3, 0]
        // Remaining: alpha (1) and Alpha (2) in original custom order -> [1, 2]
        assert_eq!(sessions_custom, vec![3, 0, 1, 2]);

        // 4. Sessions first with Alphabetical mode
        let sessions_alpha = Sidebar::order_project_indices(
            &s.repos,
            chda_config::ProjectSortMode::Alphabetical,
            true,
            has_sessions,
        );
        // Promoted: beta (3), Zebra (0) -> [3, 0]
        // Remaining: Alpha (2), alpha (1) -> [2, 1]
        assert_eq!(sessions_alpha, vec![3, 0, 2, 1]);

        // 5. Switching back to Custom mode restores original custom order
        let restored = Sidebar::order_project_indices(
            &s.repos,
            chda_config::ProjectSortMode::Custom,
            false,
            |_| false,
        );
        assert_eq!(restored, vec![0, 1, 2, 3]);
    }

    #[test]
    fn multi_repo_rows_group_member_worktrees_by_task_folder() {
        let task_path =
            |b: &str| PathBuf::from(format!("/w/acme.worktrees/{}", b.replace('/', "-")));
        let mut sb = Sidebar::new();
        for repo in ["/w/acme", "/w/acme/api", "/w/acme/web", "/w/acme/worker"] {
            sb.add_repo(repo.into());
        }
        let member = |path: &str, branch: &str, note: Option<&str>| WorktreeEntry {
            note: note.map(str::to_owned),
            ..wt(path, branch, false)
        };
        sb.set_worktrees(
            Path::new("/w/acme/api"),
            vec![
                wt("/w/acme/api", "main", true),
                member("/w/acme.worktrees/feat-login/api", "feat/login", None),
                // A single-repository worktree of a member is not a task.
                member("/w/acme/api.worktrees/solo", "solo", None),
                // Same branch, but not in the task folder.
                member("/elsewhere/web-pay", "pay", None),
            ],
        );
        sb.set_worktrees(
            Path::new("/w/acme/web"),
            vec![
                wt("/w/acme/web", "main", true),
                member("/w/acme.worktrees/pay/web", "pay", Some("Payments")),
                member(
                    "/w/acme.worktrees/feat-login/web",
                    "feat/login",
                    Some("Login\nbody"),
                ),
            ],
        );
        let members: Vec<PathBuf> = ["/w/acme/api", "/w/acme/web", "/w/acme/worker"]
            .map(PathBuf::from)
            .to_vec();
        sb.set_multi_repo(Path::new("/w/acme"), members.clone(), task_path);
        let acme = sb
            .repos
            .iter()
            .find(|r| r.path == Path::new("/w/acme"))
            .unwrap();
        assert!(acme.is_multi_repo() && !acme.is_repository());
        assert_eq!(acme.members.as_deref(), Some(members.as_slice()));
        let rows: Vec<(&str, Option<&str>, usize, Option<&str>)> = acme
            .worktrees
            .iter()
            .map(|w| {
                (
                    w.path.to_str().unwrap(),
                    w.branch.as_deref(),
                    w.members.len(),
                    w.note_title(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("/w/acme", None, 0, None),
                (
                    "/w/acme.worktrees/feat-login",
                    Some("feat/login"),
                    2,
                    Some("Login")
                ),
                ("/w/acme.worktrees/pay", Some("pay"), 1, Some("Payments")),
            ]
        );
        assert_eq!(
            acme.worktrees[1].members,
            vec![
                PathBuf::from("/w/acme.worktrees/feat-login/api"),
                PathBuf::from("/w/acme.worktrees/feat-login/web"),
            ]
        );
        // Panes, sessions and agent events land on the longest match: the
        // task folder, a member inside it, or the project root.
        let owner = |cwd: &str| {
            sb.worktree_for_path(Path::new(cwd))
                .map(|(r, w)| (r.name.clone(), w.path.display().to_string()))
        };
        assert_eq!(
            owner("/w/acme.worktrees/feat-login"),
            Some(("acme".into(), "/w/acme.worktrees/feat-login".into()))
        );
        assert_eq!(
            owner("/w/acme.worktrees/feat-login/api/src"),
            Some(("api".into(), "/w/acme.worktrees/feat-login/api".into()))
        );
        assert_eq!(
            owner("/w/acme/docs"),
            Some(("acme".into(), "/w/acme".into()))
        );
        assert_eq!(
            owner("/w/acme/api/src"),
            Some(("api".into(), "/w/acme/api".into()))
        );
        assert_eq!(
            owner("/w/acme/api.worktrees/solo"),
            Some(("api".into(), "/w/acme/api.worktrees/solo".into()))
        );
        assert_eq!(
            sb.multi_repo_task(Path::new("/w/acme.worktrees/pay"))
                .map(|(r, _)| r.name.as_str()),
            Some("acme")
        );
        assert!(sb.multi_repo_task(Path::new("/w/acme")).is_none());
        assert_eq!(
            sb.projects_of_member(Path::new("/w/acme/web")),
            vec![PathBuf::from("/w/acme")]
        );
        assert!(sb.branch_worktree(Path::new("/w/acme"), "pay").is_none());
        // Agent state survives a refresh; a member leaving the project drops
        // its worktrees from the task, and a later plain refresh ends it.
        sb.worktree_mut(Path::new("/w/acme.worktrees/feat-login"))
            .unwrap()
            .agents
            .insert("claude".into(), AgentStatus::Working);
        sb.set_multi_repo(
            Path::new("/w/acme"),
            vec![PathBuf::from("/w/acme/api")],
            task_path,
        );
        let acme = sb
            .repos
            .iter()
            .find(|r| r.path == Path::new("/w/acme"))
            .unwrap();
        assert_eq!(acme.worktrees.len(), 2);
        assert_eq!(acme.worktrees[1].members.len(), 1);
        assert_eq!(acme.worktrees[1].status(), AgentStatus::Working);
        sb.set_folder(Path::new("/w/acme"));
        assert!(!sb.repos.iter().any(|r| r.is_multi_repo()));
    }
}
