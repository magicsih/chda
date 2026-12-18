//! chda's own configuration: `~/.config/chda/config.toml`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default worktree path template (ADR-0003).
pub const DEFAULT_WORKTREE_TEMPLATE: &str = "{repo_parent}/{repo_name}.worktrees/{branch}";

/// What a tab is called when the user has not renamed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabTitle {
    /// The worktree's branch; falls back to the directory name.
    #[default]
    Branch,
    /// The last component of the working directory.
    Path,
}

/// Labels used by the sidebar's Sessions list, independent of tab titles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActiveLabel {
    /// First line of the branch note, falling back to the branch name.
    #[default]
    Alias,
    Branch,
}

/// What to run in the terminal opened for a new worktree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefaultAction {
    /// A plain shell.
    #[default]
    Terminal,
    Claude,
    Codex,
    Gemini,
    Minimax,
    Copilot,
    #[serde(rename = "opencode")]
    OpenCode,
}

impl DefaultAction {
    /// The agent this action runs, by id; `None` for a plain shell.
    pub fn agent(self) -> Option<&'static str> {
        match self {
            DefaultAction::Terminal => None,
            DefaultAction::Claude => Some("claude"),
            DefaultAction::Codex => Some("codex"),
            DefaultAction::Gemini => Some("gemini"),
            DefaultAction::Minimax => Some("minimax"),
            DefaultAction::Copilot => Some("copilot"),
            DefaultAction::OpenCode => Some("opencode"),
        }
    }
}

/// How "Update branch" brings a worktree's upstream in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PullStrategy {
    /// Fast-forward only; a diverged branch stops and offers a choice.
    #[default]
    FfOnly,
    /// Replay local commits on the upstream, unless any of them is already
    /// pushed (then it stops and offers a merge).
    Rebase,
    /// Merge commit when the branch has diverged.
    Merge,
}

/// A named way to start an agent, e.g. Claude Code with `--model opus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AgentPreset {
    /// Shown in menus: "Run <name>".
    pub name: String,
    /// Agent id, e.g. `claude` or `codex`.
    pub agent: String,
    /// Arguments added after the ones chda passes for its hooks.
    #[serde(default)]
    pub args: Vec<String>,
}

/// How projects are sorted beneath Projects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectSortMode {
    /// Saved drag-and-drop order.
    #[default]
    Custom,
    /// Sorted alphabetically by displayed project name.
    Alphabetical,
}

/// How sessions are sorted in the Sessions list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionSortMode {
    /// Workspace tab and pane order.
    #[default]
    Custom,
    /// Sorted alphabetically by session title.
    Alphabetical,
    /// Sorted by creation time (newest first).
    Creation,
}

/// One user-owned level beneath Projects. Its id survives renaming.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ProjectSection {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

/// A project made of several repositories: its root folder is a `repos`
/// entry and `repos` here names the registered repositories it groups. Its
/// worktrees create one branch in several of them, side by side in one
/// folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MultiRepoProject {
    /// Main worktree paths of the member repositories, in display order.
    pub repos: Vec<PathBuf>,
}

/// A `[[commands]]` entry: a command line run through the login shell in a
/// worktree, e.g. `name = "lazygit"`, `run = "lazygit"`, `open = "floating"`,
/// `key = "cmd-shift-g"`. Every field is optional here so one broken entry
/// does not hide the others; [`ChdaConfig::valid_commands`] checks them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct UserCommand {
    pub name: String,
    pub run: String,
    /// `tab` (the default), `split` or `floating`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// A shortcut such as `cmd-shift-g`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Where a [`UserCommand`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandTarget {
    Tab,
    Split,
    /// A terminal over the window that closes when the command succeeds.
    Floating,
}

impl UserCommand {
    pub fn target(&self) -> Option<CommandTarget> {
        match self.open.as_deref().map(str::trim) {
            None | Some("tab") => Some(CommandTarget::Tab),
            Some("split") => Some(CommandTarget::Split),
            Some("floating") => Some(CommandTarget::Floating),
            Some(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ChdaConfig {
    /// Opt-in preparation for new worktrees; approval is stored separately in private app data.
    pub repo_preparation: BTreeMap<PathBuf, PreparationPlan>,
    /// Registered repositories (main worktree paths).
    pub repos: Vec<PathBuf>,
    /// Section order. `repos` remains the registration and project-order list.
    pub project_sections: Vec<ProjectSection>,
    /// Main repository path to section id; missing ids mean Uncategorized.
    pub repo_sections: BTreeMap<PathBuf, String>,
    /// Multi-repo projects by root folder; the root is also a `repos` entry.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub multi_repo_projects: BTreeMap<PathBuf, MultiRepoProject>,
    pub uncategorized_collapsed: bool,
    /// Template with `{repo_parent}`, `{repo_name}` and `{branch}`.
    pub worktree_path_template: String,
    pub default_action: DefaultAction,
    pub tab_title: TabTitle,
    pub active_label: ActiveLabel,
    /// Hide Sessions rows while keeping the header and count visible.
    pub sessions_collapsed: bool,
    /// How sessions are ordered in the Sessions list: `custom`, `alphabetical`, or `creation`.
    pub session_sort: SessionSortMode,
    /// Hide registered folders and starred branches beneath PROJECT.
    pub project_collapsed: bool,
    /// How projects are ordered beneath Projects: `custom` or `alphabetical`.
    pub project_sort: ProjectSortMode,
    /// Bring projects with open sessions to the top.
    pub project_sessions_first: bool,
    /// Repositories that have been archived.
    pub archived_repos: Vec<PathBuf>,
    /// Whether the archived projects section in the sidebar is collapsed.
    pub archived_collapsed: bool,
    /// Repositories whose worktree lists are collapsed in PROJECT.
    pub collapsed_repos: Vec<PathBuf>,
    /// Agents offered in the sidebar and the palette, by id (`claude`,
    /// `codex`, `gemini`, `minimax`, `copilot`, `opencode`).
    pub agents: Vec<String>,
    pub sidebar_width: u32,
    pub sidebar_visible: bool,
    pub notifications: bool,
    /// Play a brief alert sound when an agent hands control back to the user.
    pub handoff_sound: bool,
    /// Keep non-essential animations still; macOS also follows the OS setting.
    pub reduce_motion: bool,
    /// Command that opens a cmd-clicked file path, with `{file}`, `{line}`
    /// and `{column}` placeholders, e.g. `zed {file}:{line}:{column}`.
    /// Unset opens the file with the system's default application.
    pub editor: Option<String>,
    /// Reopen the last window's tabs, splits and directories on launch.
    pub restore_session: bool,
    /// When restoring the last session, reopen the agent conversation a
    /// pane was running instead of a plain shell.
    pub restore_agents: bool,
    /// Theme name; replaces the Ghostty config's `theme` when set.
    pub theme: Option<String>,
    /// Pull request host per repository path, for remotes whose host chda
    /// cannot work out, e.g. `"/src/app" = "github.example.com"`.
    pub repo_hosts: BTreeMap<PathBuf, String>,
    /// What "Update branch" does when the branch has diverged.
    pub pull: PullStrategy,
    /// Named agent launches for the sidebar menu and the palette.
    pub agent_presets: Vec<AgentPreset>,
    /// Commands run for a worktree from the palette, a worktree's menu or a
    /// shortcut. Only this file defines them.
    pub commands: Vec<UserCommand>,
    /// The app the title bar's open button uses, e.g. `vscode`; picked in
    /// the title bar and saved here.
    pub open_in: Option<String>,
    /// Ask GitHub once a day whether a newer release is out.
    pub update_check: bool,
}

impl Default for ChdaConfig {
    fn default() -> Self {
        Self {
            repo_preparation: BTreeMap::new(),
            repos: Vec::new(),
            project_sections: Vec::new(),
            repo_sections: BTreeMap::new(),
            multi_repo_projects: BTreeMap::new(),
            uncategorized_collapsed: false,
            worktree_path_template: DEFAULT_WORKTREE_TEMPLATE.into(),
            default_action: DefaultAction::Terminal,
            tab_title: TabTitle::Branch,
            active_label: ActiveLabel::Alias,
            sessions_collapsed: false,
            session_sort: SessionSortMode::Custom,
            project_collapsed: false,
            project_sort: ProjectSortMode::Custom,
            project_sessions_first: false,
            archived_repos: Vec::new(),
            archived_collapsed: true,
            collapsed_repos: Vec::new(),
            agents: ["claude", "codex", "gemini", "minimax"]
                .map(String::from)
                .to_vec(),
            sidebar_width: 280,
            sidebar_visible: true,
            notifications: true,
            handoff_sound: true,
            reduce_motion: false,
            editor: None,
            restore_session: true,
            restore_agents: true,
            theme: None,
            repo_hosts: BTreeMap::new(),
            pull: PullStrategy::FfOnly,
            agent_presets: Vec::new(),
            commands: Vec::new(),
            open_in: None,
            update_check: true,
        }
    }
}

/// Section keys from before ACTIVE and IDLE became one Sessions list. Read
/// only to carry the choice over; the next save writes `sessions-collapsed`
/// alone.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct LegacySections {
    sessions_collapsed: Option<bool>,
    active_collapsed: bool,
    idle_agents_collapsed: bool,
}

/// Explicit commands in order and regular gitignored files relative to the primary checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PreparationPlan {
    pub commands: Vec<String>,
    pub files: Vec<PathBuf>,
}
impl PreparationPlan {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.files.is_empty()
    }
}

impl ChdaConfig {
    /// `$XDG_CONFIG_HOME/chda/config.toml`, default `~/.config/chda/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("chda").join("config.toml"))
    }

    /// Load from `path`; a missing file yields the defaults, a broken one an error.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    fn parse(text: &str) -> io::Result<Self> {
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        let mut config: Self = toml::from_str(text).map_err(invalid)?;
        let legacy: LegacySections = toml::from_str(text).map_err(invalid)?;
        if legacy.sessions_collapsed.is_none() {
            config.sessions_collapsed = legacy.active_collapsed && legacy.idle_agents_collapsed;
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(path, text)
    }

    pub fn repo_section(&self, repo: &Path) -> Option<&str> {
        let id = self.repo_sections.get(repo)?;
        self.project_sections
            .iter()
            .any(|s| s.id == *id)
            .then_some(id.as_str())
    }

    pub fn add_project_section(&mut self, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        // No external ids or paths: a locally unique, persistent identity.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut suffix = 0;
        let id = loop {
            let id = format!("section-{stamp:x}-{suffix}");
            if self.project_sections.iter().all(|s| s.id != id) {
                break id;
            }
            suffix += 1;
        };
        self.project_sections.push(ProjectSection {
            id: id.clone(),
            name: name.into(),
            collapsed: false,
        });
        Some(id)
    }

    pub fn assign_repo_section(&mut self, repo: &Path, section: Option<&str>) -> bool {
        if !self.repos.iter().any(|r| r == repo)
            || section.is_some_and(|id| !self.project_sections.iter().any(|s| s.id == id))
        {
            return false;
        }
        match section {
            Some(id) => {
                self.repo_sections
                    .insert(repo.to_path_buf(), id.into())
                    .as_deref()
                    != Some(id)
            }
            None => self.repo_sections.remove(repo).is_some(),
        }
    }

    pub fn is_archived(&self, repo: &Path) -> bool {
        self.archived_repos.iter().any(|r| r == repo)
    }

    pub fn archive_repo(&mut self, repo: PathBuf) -> bool {
        if !self.is_archived(&repo) {
            self.archived_repos.push(repo);
            true
        } else {
            false
        }
    }

    pub fn unarchive_repo(&mut self, repo: &Path) -> bool {
        if let Some(pos) = self.archived_repos.iter().position(|r| r == repo) {
            self.archived_repos.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn remove_project_section(&mut self, id: &str) -> bool {
        let before = self.project_sections.len();
        self.project_sections.retain(|s| s.id != id);
        self.repo_sections.retain(|_, section| section != id);
        before != self.project_sections.len()
    }

    /// The `[[commands]]` that can run, and one problem per entry that
    /// cannot: no name or command, a name used before, or an unknown `open`.
    pub fn valid_commands(&self) -> (Vec<UserCommand>, Vec<String>) {
        let mut valid: Vec<UserCommand> = Vec::new();
        let mut problems = Vec::new();
        for (i, command) in self.commands.iter().enumerate() {
            let name = command.name.trim();
            let which = if name.is_empty() {
                format!("commands entry {}", i + 1)
            } else {
                format!("command {name:?}")
            };
            let problem = if name.is_empty() {
                Some("has no name")
            } else if command.run.trim().is_empty() {
                Some("has nothing to run")
            } else if valid.iter().any(|c| c.name.trim() == name) {
                Some("repeats an earlier name")
            } else if command.target().is_none() {
                Some("has an unknown `open`; use tab, split or floating")
            } else {
                None
            };
            match problem {
                Some(why) => problems.push(format!("{which} {why}")),
                None => valid.push(command.clone()),
            }
        }
        (valid, problems)
    }

    /// The member repositories of the multi-repo project rooted at `root`.
    pub fn multi_repo_members(&self, root: &Path) -> Option<&[PathBuf]> {
        self.multi_repo_projects
            .get(root)
            .map(|p| p.repos.as_slice())
    }

    /// One message per multi-repo project setting chda cannot use: a root
    /// that is not registered, a member that is not a registered repository
    /// or is the root itself, a member listed twice, or two members whose
    /// folders share a name (both would need the same folder in a task).
    pub fn multi_repo_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (root, project) in &self.multi_repo_projects {
            let shown = root.display();
            if !self.repos.contains(root) {
                problems.push(format!(
                    "multi-repo project {shown} is not in `repos`; add the folder first"
                ));
            }
            let mut names: Vec<&std::ffi::OsStr> = Vec::new();
            for (i, member) in project.repos.iter().enumerate() {
                let problem = if member == root {
                    Some("is the project folder itself".to_owned())
                } else if project.repos[..i].contains(member) {
                    Some("is listed twice".to_owned())
                } else if !self.repos.contains(member) {
                    Some("is not a registered repository".to_owned())
                } else {
                    match member.file_name() {
                        None => Some("has no folder name".to_owned()),
                        Some(name) if names.contains(&name) => Some(format!(
                            "has the same folder name as another member ({})",
                            name.to_string_lossy()
                        )),
                        Some(name) => {
                            names.push(name);
                            None
                        }
                    }
                };
                if let Some(why) = problem {
                    problems.push(format!(
                        "multi-repo project {shown}: {} {why}",
                        member.display()
                    ));
                }
            }
        }
        problems
    }

    /// The members of the multi-repo project at `root` that a task can
    /// hold: registered, not the root, listed once and with a folder name no
    /// earlier member uses. Others are reported by [`Self::multi_repo_problems`].
    pub fn usable_multi_repo_members(&self, root: &Path) -> Vec<PathBuf> {
        let mut usable: Vec<PathBuf> = Vec::new();
        for member in self.multi_repo_members(root).unwrap_or_default() {
            let name = member.file_name();
            if member != root
                && name.is_some()
                && self.repos.contains(member)
                && !usable.iter().any(|u| u == member || u.file_name() == name)
            {
                usable.push(member.clone());
            }
        }
        usable
    }

    /// The folder of the multi-repo worktree on `branch` of the project at
    /// `root`: the worktree path template applied to the root, so the
    /// default puts it beside the root like a repository's worktrees.
    pub fn multi_repo_task_path(&self, root: &Path, branch: &str) -> PathBuf {
        self.worktree_path(root, branch)
    }

    /// Resolve the worktree path for `branch` of the repository at `repo`.
    /// Slashes in the branch become dashes so the path stays flat.
    pub fn worktree_path(&self, repo: &Path, branch: &str) -> PathBuf {
        let parent = repo.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let branch = branch.replace('/', "-");
        PathBuf::from(
            self.worktree_path_template
                .replace("{repo_parent}", &parent.to_string_lossy())
                .replace("{repo_name}", &name)
                .replace("{branch}", &branch),
        )
    }
}

/// Fill an editor command template. The template is split on blanks first,
/// so a path with spaces stays one argument. Missing line or column numbers
/// default to 1.
pub fn editor_command(
    template: &str,
    file: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Vec<String> {
    let file = file.to_string_lossy();
    let line = line.unwrap_or(1).to_string();
    let column = column.unwrap_or(1).to_string();
    template
        .split_whitespace()
        .map(|t| {
            t.replace("{file}", &file)
                .replace("{line}", &line)
                .replace("{column}", &column)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn project_sections_keep_identity_order_and_unclassified_projects() {
        let mut c = super::ChdaConfig::parse("repos = ['/a', '/b', '/folder']").unwrap();
        assert!(c.project_sections.is_empty());
        let first = c.add_project_section(" Work ").unwrap();
        let second = c.add_project_section("Personal").unwrap();
        assert!(c.add_project_section("  ").is_none());
        assert_ne!(first, second);
        assert!(c.assign_repo_section(std::path::Path::new("/b"), Some(&first)));
        assert!(c.assign_repo_section(std::path::Path::new("/folder"), Some(&first)));
        assert!(!c.assign_repo_section(std::path::Path::new("/missing"), Some(&first)));
        assert!(!c.assign_repo_section(std::path::Path::new("/a"), Some("missing")));
        c.project_sections[0].name = "Renamed".into();
        c.project_sections[0].collapsed = true;
        assert_eq!(
            c.repo_section(std::path::Path::new("/b")),
            Some(first.as_str())
        );
        c.project_sections.swap(0, 1);
        let serialized = toml::to_string(&c).unwrap();
        let mut again = super::ChdaConfig::parse(&serialized).unwrap();
        assert_eq!(c, again);
        assert!(again.remove_project_section(&first));
        assert_eq!(again.repo_section(std::path::Path::new("/b")), None);
        assert_eq!(again.repos, c.repos);
        again.repo_sections.insert("/a".into(), "deleted-id".into());
        assert_eq!(again.repo_section(std::path::Path::new("/a")), None);
        assert!(!again.assign_repo_section(std::path::Path::new("/folder"), None));
    }
    use super::*;

    #[test]
    fn multi_repo_projects_round_trip_and_report_unusable_members() {
        let text = r#"repos = ["/w/acme", "/w/acme/api", "/w/acme/web", "/x/api"]

[multi-repo-projects."/w/acme"]
repos = ["/w/acme/api", "/w/acme/web", "/w/acme/web", "/x/api", "/w/acme", "/w/gone"]
"#;
        let c = ChdaConfig::parse(text).unwrap();
        let root = Path::new("/w/acme");
        assert_eq!(c.multi_repo_members(root).unwrap().len(), 6);
        assert_eq!(
            c.usable_multi_repo_members(root),
            vec![PathBuf::from("/w/acme/api"), PathBuf::from("/w/acme/web")]
        );
        let problems = c.multi_repo_problems();
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("/w/acme/web is listed twice"))
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("same folder name") && p.contains("/x/api"))
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("is the project folder itself"))
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("/w/gone is not a registered repository"))
        );
        assert_eq!(
            c.multi_repo_task_path(root, "feat/login"),
            PathBuf::from("/w/acme.worktrees/feat-login")
        );
        // Task folders follow a custom worktree template like any worktree.
        let custom = ChdaConfig {
            worktree_path_template: "/tmp/trees/{repo_name}/{branch}".into(),
            ..c.clone()
        };
        assert_eq!(
            custom.multi_repo_task_path(root, "feat/login"),
            PathBuf::from("/tmp/trees/acme/feat-login")
        );
        let again = ChdaConfig::parse(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(again, c);
        let unregistered =
            ChdaConfig::parse("repos = []\n[multi-repo-projects.\"/w/acme\"]\nrepos = []\n")
                .unwrap();
        assert_eq!(unregistered.multi_repo_problems().len(), 1);
        assert!(ChdaConfig::default().multi_repo_projects.is_empty());
        assert!(
            !toml::to_string(&ChdaConfig::default())
                .unwrap()
                .contains("[multi-repo")
        );
    }

    #[test]
    fn round_trips_and_resolves_worktree_paths() {
        let dir = std::env::temp_dir().join(format!("chda-cfg-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = ChdaConfig::load(&path).unwrap();
        assert_eq!(c, ChdaConfig::default());
        c.repos.push("/src/app".into());
        c.default_action = DefaultAction::Claude;
        c.active_label = ActiveLabel::Branch;
        c.sessions_collapsed = true;
        c.project_collapsed = true;
        c.repo_preparation.insert(
            "/src/app".into(),
            PreparationPlan {
                commands: vec!["printf 'two words'\ntrue".into(), "npm ci".into()],
                files: vec!["local/한글 space.env".into(), "local/new\nline.env".into()],
            },
        );
        c.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("default-action = \"claude\""), "{text}");
        assert!(text.contains("sessions-collapsed = true"), "{text}");
        assert_eq!(ChdaConfig::load(&path).unwrap(), c);
        assert_eq!(
            c.worktree_path(Path::new("/src/app"), "feat/x"),
            PathBuf::from("/src/app.worktrees/feat-x")
        );
        fs::write(
            &path,
            "sidebar-width = 320\nunknown = 1\n[repo-hosts]\n\"/src/app\" = \"github.example.com\"\n",
        )
        .unwrap();
        let c = ChdaConfig::load(&path).unwrap();
        assert_eq!(c.sidebar_width, 320);
        assert_eq!(c.active_label, ActiveLabel::Alias);
        assert!(!c.sessions_collapsed);
        assert!(!c.project_collapsed);
        assert_eq!(
            c.repo_hosts.get(Path::new("/src/app")).map(String::as_str),
            Some("github.example.com")
        );
        assert_eq!(c.agents, vec!["claude", "codex", "gemini", "minimax"]);
        assert_eq!(c.pull, PullStrategy::FfOnly);
        fs::write(&path, "pull = \"rebase\"\n").unwrap();
        assert_eq!(ChdaConfig::load(&path).unwrap().pull, PullStrategy::Rebase);
        fs::write(&path, "pull = \"ff-only\"\n").unwrap();
        assert_eq!(ChdaConfig::load(&path).unwrap().pull, PullStrategy::FfOnly);
        fs::write(&path, "default-action = \"opencode\"\n").unwrap();
        let c = ChdaConfig::load(&path).unwrap();
        assert_eq!(c.default_action.agent(), Some("opencode"));
        fs::write(
            &path,
            "default-action = 'minimax'\nagents = ['codex', 'gemini']\n",
        )
        .unwrap();
        let c = ChdaConfig::load(&path).unwrap();
        assert_eq!(c.default_action.agent(), Some("minimax"));
        assert_eq!(
            c.agents,
            ["codex", "gemini"],
            "an explicit list is preserved"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn existing_config_with_starred_entries_loads_and_drops_obsolete_entries_on_save() {
        let dir = std::env::temp_dir().join(format!("chda-starred-retired-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            r#"repos = ["/src/a", "/src/b"]
sidebar-width = 320

[[starred]]
repo = "/src/a"
branch = "main"

[[starred]]
repo = "/src/a"
branch = "feat/x"
"#,
        )
        .unwrap();
        let loaded = ChdaConfig::load(&path).unwrap();
        assert_eq!(
            loaded.repos,
            vec![PathBuf::from("/src/a"), PathBuf::from("/src/b")]
        );
        assert_eq!(loaded.sidebar_width, 320);
        loaded.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("starred"),
            "retired starred entries are dropped on save: {text}"
        );
        assert!(text.contains("/src/a"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_commands_are_reported_and_the_rest_load() {
        let config: ChdaConfig = toml::from_str(
            r#"
[[commands]]
name = "lazygit"
run = "lazygit"
open = "floating"
key = "cmd-shift-g"

[[commands]]
run = "nameless"

[[commands]]
name = "lazygit"
run = "again"

[[commands]]
name = "watch"
run = "cargo watch"
open = "window"

[[commands]]
name = "tests"
run = "cargo test"
open = "split"
"#,
        )
        .unwrap();
        let (valid, problems) = config.valid_commands();
        let names: Vec<_> = valid.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["lazygit", "tests"]);
        assert_eq!(valid[0].target(), Some(CommandTarget::Floating));
        assert_eq!(valid[1].target(), Some(CommandTarget::Split));
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("entry 2 has no name"), "{problems:?}");
        assert!(problems[1].contains("repeats"), "{problems:?}");
        assert!(problems[2].contains("unknown `open`"), "{problems:?}");
        // Saving keeps every entry as written.
        let text = toml::to_string(&config).unwrap();
        let again: ChdaConfig = toml::from_str(&text).unwrap();
        assert_eq!(again.commands, config.commands);
    }

    #[test]
    fn agent_presets_round_trip() {
        let dir = std::env::temp_dir().join(format!("chda-presets-{}", std::process::id()));
        let path = dir.join("config.toml");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            concat!(
                "theme = \"x\"\n",
                "[[agent-presets]]\nname = \"Opus\"\nagent = \"claude\"\nargs = [\"--model\", \"opus\"]\n",
                "[[agent-presets]]\nname = \"Codex auto\"\nagent = \"codex\"\n",
            ),
        )
        .unwrap();
        let c = ChdaConfig::load(&path).unwrap();
        assert_eq!(
            c.agent_presets,
            vec![
                AgentPreset {
                    name: "Opus".into(),
                    agent: "claude".into(),
                    args: vec!["--model".into(), "opus".into()],
                },
                AgentPreset {
                    name: "Codex auto".into(),
                    agent: "codex".into(),
                    args: Vec::new(),
                },
            ]
        );
        c.save(&path).unwrap();
        assert_eq!(ChdaConfig::load(&path).unwrap(), c);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn legacy_session_collapse_keys_migrate() {
        let parse = |text: &str| ChdaConfig::parse(text).unwrap().sessions_collapsed;
        assert!(parse(
            "active-collapsed = true\nidle-agents-collapsed = true\n"
        ));
        for one in [
            "active-collapsed = true\n",
            "idle-agents-collapsed = true\n",
            "active-collapsed = true\nidle-agents-collapsed = false\n",
            "",
        ] {
            assert!(!parse(one), "{one:?}");
        }
        // The new key wins over the legacy ones either way.
        assert!(!parse(
            "sessions-collapsed = false\nactive-collapsed = true\nidle-agents-collapsed = true\n"
        ));
        assert!(parse(
            "sessions-collapsed = true\nactive-collapsed = false\n"
        ));
        // Saving writes only the new key, so the legacy ones disappear.
        let mut c = ChdaConfig::parse(
            "active-collapsed = true\nidle-agents-collapsed = true\nproject-collapsed = true\n",
        )
        .unwrap();
        assert!(c.sessions_collapsed && c.project_collapsed);
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("sessions-collapsed = true"), "{text}");
        assert!(!text.contains("active-collapsed") && !text.contains("idle-agents"));
        c.sessions_collapsed = false;
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(!ChdaConfig::parse(&text).unwrap().sessions_collapsed);
        assert!(ChdaConfig::parse("active-collapsed = 3\n").is_err());
    }

    #[test]
    fn project_sort_and_sessions_first_roundtrip() {
        let text = "project-sort = \"alphabetical\"\nproject-sessions-first = true\n";
        let config = ChdaConfig::parse(text).unwrap();
        assert_eq!(config.project_sort, ProjectSortMode::Alphabetical);
        assert!(config.project_sessions_first);

        let serialized = toml::to_string_pretty(&config).unwrap();
        assert!(serialized.contains("project-sort = \"alphabetical\""));
        assert!(serialized.contains("project-sessions-first = true"));

        let default_config = ChdaConfig::default();
        assert_eq!(default_config.project_sort, ProjectSortMode::Custom);
        assert!(!default_config.project_sessions_first);
    }

    #[test]
    fn session_sort_and_archived_repos_roundtrip() {
        let text = "session-sort = \"creation\"\narchived-repos = [\"/path/to/repo\"]\narchived-collapsed = false\n";
        let mut config = ChdaConfig::parse(text).unwrap();
        assert_eq!(config.session_sort, SessionSortMode::Creation);
        assert_eq!(config.archived_repos, vec![PathBuf::from("/path/to/repo")]);
        assert!(!config.archived_collapsed);
        assert!(config.is_archived(Path::new("/path/to/repo")));

        // Archive another repo
        assert!(config.archive_repo(PathBuf::from("/path/to/other")));
        assert!(!config.archive_repo(PathBuf::from("/path/to/other"))); // already archived
        assert!(config.is_archived(Path::new("/path/to/other")));

        // Unarchive
        assert!(config.unarchive_repo(Path::new("/path/to/repo")));
        assert!(!config.unarchive_repo(Path::new("/path/to/repo"))); // already removed
        assert!(!config.is_archived(Path::new("/path/to/repo")));

        let serialized = toml::to_string_pretty(&config).unwrap();
        assert!(serialized.contains("session-sort = \"creation\""));
        assert!(serialized.contains("archived-repos = [\"/path/to/other\"]"));
        assert!(serialized.contains("archived-collapsed = false"));

        let default_config = ChdaConfig::default();
        assert_eq!(default_config.session_sort, SessionSortMode::Custom);
        assert!(default_config.archived_repos.is_empty());
        assert!(default_config.archived_collapsed);
    }

    #[test]
    fn handoff_sound_defaults_and_roundtrips() {
        let default_config = ChdaConfig::default();
        assert!(default_config.handoff_sound);

        let parsed = ChdaConfig::parse("handoff-sound = false\n").unwrap();
        assert!(!parsed.handoff_sound);

        let serialized = toml::to_string_pretty(&parsed).unwrap();
        assert!(serialized.contains("handoff-sound = false"));
        assert_eq!(ChdaConfig::parse(&serialized).unwrap(), parsed);
    }

    #[test]
    fn editor_templates_keep_paths_whole() {
        assert_eq!(
            editor_command(
                "code --goto {file}:{line}:{column}",
                Path::new("/a b/c.rs"),
                Some(3),
                None
            ),
            vec!["code", "--goto", "/a b/c.rs:3:1"]
        );
    }
}
