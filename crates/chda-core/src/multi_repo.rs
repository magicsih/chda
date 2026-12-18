//! Multi-repo projects: one branch in several repositories, side by side in
//! one task folder, so a single terminal or agent works across all of them.
//!
//! A task folder holds one git worktree per member, named after the
//! member's folder, plus guidance files for agents. Tasks are never stored:
//! [`crate::Sidebar::multi_repo_rows`] finds them in the members' worktree
//! lists.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// First line of the guidance files chda writes into a task folder. A file
/// without it belongs to the user and is never rewritten or deleted.
pub const GUIDANCE_MARKER: &str =
    "<!-- chda: multi-repo worktree guidance. Delete this line to keep your own edits. -->";

/// Guidance files chda keeps in a task folder: `AGENTS.md` for Codex and
/// other agents that read it, `CLAUDE.md` importing it for Claude Code.
pub const GUIDANCE_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

/// Files the system leaves in a folder the user only looked at; they do not
/// keep a task folder from being removed.
const FOLDER_LITTER: [&str; 1] = [".DS_Store"];

fn is_litter(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| FOLDER_LITTER.iter().any(|l| n == *l))
        && path.symlink_metadata().is_ok_and(|m| m.is_file())
}

/// The folder of `repo`'s worktree inside the task folder `task`.
pub fn member_path(task: &Path, repo: &Path) -> PathBuf {
    task.join(repo.file_name().unwrap_or_default())
}

/// Repositories whose main checkout is a direct child of `folder`, by name.
/// Hidden folders are skipped.
pub fn child_repositories(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut repos: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|child| chda_git::main_worktree(child).is_ok_and(|main| same_folder(&main, child)))
        .collect();
    repos.sort();
    repos
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Why creating a multi-repo worktree stopped. Nothing it created is left
/// behind.
#[derive(Debug)]
pub struct MultiRepoError {
    /// The member that failed; `None` when the request itself was invalid.
    pub repo: Option<PathBuf>,
    pub message: String,
}

impl fmt::Display for MultiRepoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.repo {
            Some(repo) => write!(
                f,
                "{}: {}",
                repo.file_name().unwrap_or_default().to_string_lossy(),
                self.message
            ),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for MultiRepoError {}

/// What [`create_multi_repo_worktree`] or [`add_multi_repo_member`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedTask {
    /// `(repository, member worktree)` in the order given.
    pub members: Vec<(PathBuf, PathBuf)>,
    /// Members whose note could not be saved, with the reason.
    pub note_errors: Vec<String>,
}

/// Create `branch` in each of `members` inside the task folder `task`: a new
/// branch from the member's HEAD, or a checkout of its existing local
/// branch. Validation runs before any git command; if a member fails, the
/// worktrees and branches this call made are removed again, branches that
/// existed before are kept, and the error names the member. A non-empty
/// `note` becomes each branch's description.
pub fn create_multi_repo_worktree(
    task: &Path,
    branch: &str,
    members: &[PathBuf],
    note: &str,
) -> Result<CreatedTask, MultiRepoError> {
    let invalid = |message: String| MultiRepoError {
        repo: None,
        message,
    };
    if members.is_empty() {
        return Err(invalid("pick at least one repository".into()));
    }
    if branch.trim().is_empty() {
        return Err(invalid("the branch name is empty".into()));
    }
    if task.exists() {
        return Err(invalid(format!("{} already exists", task.display())));
    }
    for (i, member) in members.iter().enumerate() {
        let name = member.file_name();
        if name.is_none() || members[..i].iter().any(|m| m.file_name() == name) {
            return Err(invalid(format!(
                "{} needs a folder name no other repository in the worktree uses",
                member.display()
            )));
        }
    }
    let mut created: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    for member in members {
        let path = member_path(task, member);
        // Rollback force-deletes only branches this run created, so when
        // the check fails the branch counts as the user's.
        let existed = chda_git::has_local_branch(member, branch).unwrap_or(true);
        if let Err(e) = crate::create_worktree(member, branch, &path, None) {
            roll_back(task, branch, &created);
            return Err(MultiRepoError {
                repo: Some(member.clone()),
                message: e.to_string(),
            });
        }
        created.push((member.clone(), path, existed));
    }
    let mut note_errors = Vec::new();
    if !note.trim().is_empty() {
        for (repo, _, _) in &created {
            if let Err(e) = crate::set_note(repo, branch, note) {
                note_errors.push(format!(
                    "{}: {e}",
                    repo.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }
    Ok(CreatedTask {
        members: created.into_iter().map(|(r, p, _)| (r, p)).collect(),
        note_errors,
    })
}

/// Undo a partial creation: remove each new worktree, delete branches that
/// did not exist before, then the task folder if nothing else is in it.
fn roll_back(task: &Path, branch: &str, created: &[(PathBuf, PathBuf, bool)]) {
    for (repo, path, existed) in created.iter().rev() {
        let _ = chda_git::remove_worktree(repo, path, true);
        if !existed {
            let _ = chda_git::delete_branch(repo, branch, true);
        }
    }
    // A refresh may have written guidance into the folder meanwhile.
    let _ = prune_task_folder(task);
}

/// Add `repo` to an existing multi-repo worktree: `branch` in its own
/// folder inside `task`. The task's `note` becomes the branch's
/// description unless the branch already has one of its own.
pub fn add_multi_repo_member(
    task: &Path,
    branch: &str,
    repo: &Path,
    note: &str,
) -> io::Result<CreatedTask> {
    if !task.is_dir() {
        return Err(io::Error::other(format!(
            "{} no longer exists",
            task.display()
        )));
    }
    let path = member_path(task, repo);
    let own_note = chda_git::branch_descriptions(repo)
        .ok()
        .and_then(|notes| notes.get(branch).cloned())
        .is_some_and(|n| !n.trim().is_empty());
    crate::create_worktree(repo, branch, &path, None)?;
    let mut note_errors = Vec::new();
    if !note.trim().is_empty()
        && !own_note
        && let Err(e) = crate::set_note(repo, branch, note)
    {
        note_errors.push(format!(
            "{}: {e}",
            repo.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    Ok(CreatedTask {
        members: vec![(repo.to_path_buf(), path)],
        note_errors,
    })
}

/// Write `AGENTS.md` and `CLAUDE.md` into the task folder: which folders are
/// which repository, that git runs inside each of them and that each
/// repository's own instructions come first. Files whose first line is not
/// [`GUIDANCE_MARKER`] are the user's and stay as they are.
pub fn write_task_guidance(
    task: &Path,
    branch: &str,
    note: Option<&str>,
    members: &[(PathBuf, PathBuf)],
) -> io::Result<()> {
    let mut agents = format!(
        "{GUIDANCE_MARKER}\n\
         # Multi-repo worktree: {branch}\n\n\
         This folder is not a git repository. Each folder below is a git \
         worktree of a separate repository, all on branch `{branch}`:\n\n"
    );
    for (repo, path) in members {
        let folder = path.file_name().unwrap_or_default().to_string_lossy();
        agents.push_str(&format!(
            "- `{folder}/`: worktree of `{}`\n",
            repo.display()
        ));
    }
    agents.push_str(
        "\nRun git commands inside each folder, never here. Before changing a \
         repository, read its own AGENTS.md or CLAUDE.md. Commit, push and \
         open pull requests per repository.\n",
    );
    if let Some(note) = note.map(str::trim).filter(|n| !n.is_empty()) {
        agents.push_str(&format!("\n## Task\n\n{note}\n"));
    }
    let claude = format!("{GUIDANCE_MARKER}\n@AGENTS.md\n");
    for (name, text) in GUIDANCE_FILES.into_iter().zip([agents, claude]) {
        let file = task.join(name);
        if owned_by_chda(&file)? {
            fs::write(&file, text)?;
        }
    }
    Ok(())
}

/// Missing, or a regular file whose first line is [`GUIDANCE_MARKER`].
fn owned_by_chda(file: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
        Ok(meta) if !meta.is_file() => Ok(false),
        Ok(_) => Ok(fs::read_to_string(file)
            .map(|text| text.lines().next() == Some(GUIDANCE_MARKER))
            .unwrap_or(false)),
    }
}

/// After its members are gone, remove chda's guidance files and the task
/// folder itself. Anything else in it is kept; the names of what stayed are
/// returned so the user can be told.
pub fn remove_task_folder(task: &Path) -> io::Result<Vec<String>> {
    if !task.exists() {
        return Ok(Vec::new());
    }
    for name in GUIDANCE_FILES {
        let file = task.join(name);
        if file.exists() && owned_by_chda(&file)? {
            fs::remove_file(&file)?;
        }
    }
    let (litter, mut left): (Vec<PathBuf>, Vec<PathBuf>) = fs::read_dir(task)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .partition(|p| is_litter(p));
    if left.is_empty() {
        for file in litter {
            fs::remove_file(file)?;
        }
        fs::remove_dir(task)?;
    }
    left.sort();
    Ok(left
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect())
}

/// Remove a task folder that holds nothing but chda's own guidance files,
/// as when its last member worktree was deleted from that repository's row.
/// Returns whether it was removed; any other content leaves it untouched.
pub fn prune_task_folder(task: &Path) -> io::Result<bool> {
    if !task.is_dir() {
        return Ok(false);
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(task)? {
        let path = entry?.path();
        let guidance = path
            .file_name()
            .is_some_and(|n| GUIDANCE_FILES.iter().any(|g| n == *g));
        if !is_litter(&path) && (!guidance || !owned_by_chda(&path)?) {
            return Ok(false);
        }
        files.push(path);
    }
    for file in files {
        fs::remove_file(file)?;
    }
    fs::remove_dir(task)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("chda-multi-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn branches(repo: &Path) -> Vec<String> {
        chda_git::local_branches(repo).unwrap()
    }

    #[test]
    fn finds_direct_child_repositories_only() {
        let root = scratch("children");
        let acme = root.join("acme");
        repo(&acme.join("web"));
        repo(&acme.join("api"));
        fs::create_dir_all(acme.join("docs/inner")).unwrap();
        repo(&acme.join("docs/inner/nested"));
        repo(&acme.join(".hidden"));
        fs::write(acme.join("README.md"), "x").unwrap();
        assert_eq!(
            child_repositories(&acme),
            vec![acme.join("api"), acme.join("web")]
        );
        assert!(child_repositories(&root.join("missing")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creates_one_branch_in_each_member_with_notes() {
        let root = scratch("create");
        let (api, web) = (root.join("acme/api"), root.join("acme/web"));
        repo(&api);
        repo(&web);
        git(&web, &["branch", "login"]);
        let task = root.join("acme.worktrees/login");
        let created =
            create_multi_repo_worktree(&task, "login", &[api.clone(), web.clone()], "Login\nmore")
                .unwrap();
        assert_eq!(
            created.members,
            vec![
                (api.clone(), task.join("api")),
                (web.clone(), task.join("web"))
            ]
        );
        assert!(created.note_errors.is_empty());
        for (repo, path) in &created.members {
            assert_eq!(
                chda_git::current_branch(path).unwrap().as_deref(),
                Some("login")
            );
            assert_eq!(
                chda_git::branch_descriptions(repo)
                    .unwrap()
                    .get("login")
                    .map(String::as_str),
                Some("Login\nmore")
            );
        }
        let again =
            create_multi_repo_worktree(&task, "login", std::slice::from_ref(&api), "").unwrap_err();
        assert!(again.repo.is_none() && again.message.contains("already exists"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failing_member_rolls_back_only_what_this_run_made() {
        let root = scratch("rollback");
        let (api, web, worker) = (
            root.join("acme/api"),
            root.join("acme/web"),
            root.join("acme/worker"),
        );
        repo(&api);
        repo(&web);
        repo(&worker);
        // web already has the branch, next to a tag of the same name;
        // worker has it checked out elsewhere, so its worktree cannot be
        // added.
        git(&web, &["branch", "login"]);
        git(&web, &["tag", "login"]);
        git(
            &worker,
            &["worktree", "add", "-q", "-b", "login", "../other-login"],
        );
        let task = root.join("acme.worktrees/login");
        let err = create_multi_repo_worktree(
            &task,
            "login",
            &[api.clone(), web.clone(), worker.clone()],
            "note",
        )
        .unwrap_err();
        assert_eq!(err.repo.as_deref(), Some(worker.as_path()));
        assert!(err.to_string().starts_with("worker: "), "{err}");
        assert!(!task.exists());
        assert!(!branches(&api).contains(&"login".to_owned()));
        let web_branch = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "--quiet", "refs/heads/login"])
            .current_dir(&web)
            .status()
            .unwrap();
        assert!(web_branch.success(), "web's own branch survives");
        let linked = |r: &Path| {
            chda_git::list_worktrees(r)
                .unwrap()
                .into_iter()
                .filter(|w| !w.is_main)
                .count()
        };
        assert_eq!((linked(&api), linked(&web)), (0, 0));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_requests_before_running_git() {
        let root = scratch("invalid");
        let (a, b) = (root.join("one/api"), root.join("two/api"));
        repo(&a);
        repo(&b);
        let task = root.join("t");
        let empty = create_multi_repo_worktree(&task, "x", &[], "").unwrap_err();
        assert!(empty.message.contains("at least one"));
        let same = create_multi_repo_worktree(&task, "x", &[a.clone(), b], "").unwrap_err();
        assert!(same.message.contains("folder name"));
        let blank =
            create_multi_repo_worktree(&task, " ", std::slice::from_ref(&a), "").unwrap_err();
        assert!(blank.message.contains("empty"));
        assert!(!branches(&a).contains(&"x".to_owned()));
        assert!(!task.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn adds_a_member_to_an_existing_task() {
        let root = scratch("add");
        let (api, web) = (root.join("acme/api"), root.join("acme/web"));
        repo(&api);
        repo(&web);
        let task = root.join("acme.worktrees/login");
        create_multi_repo_worktree(&task, "login", std::slice::from_ref(&api), "Passkeys").unwrap();
        // The task's note comes along, so the new branch reads like the others.
        let added = add_multi_repo_member(&task, "login", &web, "Passkeys").unwrap();
        let path = task.join("web");
        assert_eq!(
            added,
            CreatedTask {
                members: vec![(web.clone(), path.clone())],
                note_errors: Vec::new(),
            }
        );
        assert_eq!(
            chda_git::current_branch(&path).unwrap().as_deref(),
            Some("login")
        );
        assert_eq!(
            chda_git::branch_descriptions(&web)
                .unwrap()
                .get("login")
                .map(String::as_str),
            Some("Passkeys")
        );
        assert!(add_multi_repo_member(&root.join("gone"), "login", &web, "").is_err());

        // A branch that already has a note of its own keeps it.
        let worker = root.join("acme/worker");
        repo(&worker);
        git(&worker, &["branch", "login"]);
        crate::set_note(&worker, "login", "Worker's own note").unwrap();
        add_multi_repo_member(&task, "login", &worker, "Passkeys").unwrap();
        assert_eq!(
            chda_git::branch_descriptions(&worker)
                .unwrap()
                .get("login")
                .map(String::as_str),
            Some("Worker's own note")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn guidance_files_are_rewritten_until_the_user_takes_them_over() {
        let root = scratch("guidance");
        let task = root.join("task");
        fs::create_dir_all(&task).unwrap();
        let members = vec![(PathBuf::from("/w/acme/api"), task.join("api"))];
        write_task_guidance(&task, "login", Some("Login revamp"), &members).unwrap();
        let agents = fs::read_to_string(task.join("AGENTS.md")).unwrap();
        assert!(agents.starts_with(GUIDANCE_MARKER));
        assert!(agents.contains("- `api/`: worktree of `/w/acme/api`"));
        assert!(agents.contains("branch `login`"));
        assert!(agents.contains("Login revamp"));
        assert_eq!(
            fs::read_to_string(task.join("CLAUDE.md")).unwrap(),
            format!("{GUIDANCE_MARKER}\n@AGENTS.md\n")
        );
        let more = vec![
            members[0].clone(),
            (PathBuf::from("/w/acme/web"), task.join("web")),
        ];
        fs::write(task.join("CLAUDE.md"), "my own rules\n").unwrap();
        write_task_guidance(&task, "login", None, &more).unwrap();
        let agents = fs::read_to_string(task.join("AGENTS.md")).unwrap();
        assert!(agents.contains("`web/`") && !agents.contains("Login revamp"));
        assert_eq!(
            fs::read_to_string(task.join("CLAUDE.md")).unwrap(),
            "my own rules\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_task_folder_keeps_the_users_files() {
        let root = scratch("remove");
        let task = root.join("task");
        fs::create_dir_all(&task).unwrap();
        write_task_guidance(&task, "b", None, &[]).unwrap();
        assert_eq!(remove_task_folder(&task).unwrap(), Vec::<String>::new());
        assert!(!task.exists());
        fs::create_dir_all(&task).unwrap();
        write_task_guidance(&task, "b", None, &[]).unwrap();
        fs::write(task.join("plan.md"), "keep").unwrap();
        fs::write(task.join("CLAUDE.md"), "mine").unwrap();
        assert_eq!(
            remove_task_folder(&task).unwrap(),
            vec!["CLAUDE.md".to_owned(), "plan.md".to_owned()]
        );
        assert!(!task.join("AGENTS.md").exists());
        assert!(remove_task_folder(&root.join("gone")).unwrap().is_empty());
        // Finder's metadata does not keep a folder alive.
        let finder = root.join("finder");
        fs::create_dir_all(&finder).unwrap();
        write_task_guidance(&finder, "b", None, &[]).unwrap();
        fs::write(finder.join(".DS_Store"), "x").unwrap();
        assert!(remove_task_folder(&finder).unwrap().is_empty());
        assert!(!finder.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn roll_back_removes_guidance_a_refresh_wrote_meanwhile() {
        let root = scratch("rollback-guidance");
        let task = root.join("task");
        fs::create_dir_all(&task).unwrap();
        write_task_guidance(&task, "b", None, &[]).unwrap();
        roll_back(&task, "b", &[]);
        assert!(!task.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_task_folder_removes_only_a_folder_of_chda_files() {
        let dir = scratch("prune");
        let task = dir.join("feat");
        fs::create_dir_all(&task).unwrap();
        write_task_guidance(&task, "feat", None, &[]).unwrap();
        fs::write(task.join("notes.txt"), "mine").unwrap();
        assert!(!prune_task_folder(&task).unwrap());
        assert!(
            task.join("AGENTS.md").exists(),
            "nothing removed while other files stay"
        );
        fs::remove_file(task.join("notes.txt")).unwrap();
        fs::write(task.join("CLAUDE.md"), "my own guidance").unwrap();
        assert!(
            !prune_task_folder(&task).unwrap(),
            "a file the user took over stays"
        );
        fs::remove_file(task.join("CLAUDE.md")).unwrap();
        fs::write(task.join(".DS_Store"), "x").unwrap();
        assert!(prune_task_folder(&task).unwrap());
        assert!(!task.exists());
        assert!(!prune_task_folder(&task).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }
}
