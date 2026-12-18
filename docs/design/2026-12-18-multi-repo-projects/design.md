# Multi-repo projects

Status: approved by the owner on 2026-12-18: a shared task folder, member
repositories stay listed as projects, guidance files are written by default,
and the change is tested at L3 and released publicly. Baseline: `d6b1dc6`
(v1.10.0). The release follows `docs/releasing.md`. Decision record:
[ADR 0025](../../decisions/0025-multi-repo-task-folders.md).

## Problem

chda creates one worktree per repository and opens one terminal or agent in
it. A change in a service-oriented or multi-repository product usually spans
several repositories (for example `api`, `web` and `worker`). Today the user
creates the same branch in each repository separately, gets one folder per
repository in unrelated places, and runs one agent session per repository.
No single session can read and edit all of them, and the sidebar shows three
unrelated rows for one task.

## Goal

One action creates the same branch in the repositories the user picks, side
by side in one task folder. One terminal or agent opened in that folder works
across all of them, and the sidebar shows the task as one row with the state
of each repository.

Non-goals for this change: cross-repository pull requests or merges,
running one command in every repository, MCP creation of multi-repo
worktrees, Windows behaviour beyond building.

## Concepts

- **Multi-repo project**: a third kind of project next to a repository and a
  plain folder. It has a root folder (usually the folder that already holds
  the main checkouts, such as `~/work/acme`) and a list of member
  repositories, which stay registered repositories.
- **Multi-repo worktree**: a task folder that holds one git worktree per
  chosen member, all on the same branch:

```text
~/work/acme/                     multi-repo project root (main checkouts)
  api/  web/  worker/
~/work/acme.worktrees/login/     multi-repo worktree (task folder)
  AGENTS.md  CLAUDE.md           written by chda, outside every repository
  api/                           git worktree of ~/work/acme/api, branch login
  web/                           git worktree of ~/work/acme/web, branch login
```

The task folder comes from the existing `worktree-path-template` applied to
the project root, so the default layout mirrors single-repository worktrees:
`{repo_parent}/{repo_name}.worktrees/{branch}`. Each member worktree is
`<task folder>/<member folder name>`. Member folder names must be unique in
a project.

## User flows

1. **Create the project.** Adding a folder that is not a repository but has
   at least two repositories as direct children offers a third choice,
   "Add as multi-repo project", next to "Initialize git" and "Add as
   folder". The prompt names the repositories it found. The children that
   are not registered yet are registered in the same section. An existing
   plain folder's menu offers "Use as multi-repo project...".
2. **Edit members.** The project menu's "Edit repositories..." sheet lists
   registered repositories with checkboxes, current members and children of
   the root first. Removing a member never touches its worktrees. "Use as
   plain folder" turns the project back into a folder; nothing on disk
   changes.
3. **Create a multi-repo worktree.** "New worktree..." on the project
   (header button, menu, `cmd-n` while focused in the project folder or a
   task folder, palette) opens a sheet with Branch (random suggestion), Note
   and Repositories (all members checked; each shows whether the branch
   already exists there and will be checked out). The destination folder and
   the checked repositories are shown. Create with no repository checked
   says so in the sheet. Focused inside a member worktree, `cmd-n` keeps
   creating a worktree of that repository alone.
4. **Work.** The new task folder opens with the configured default action
   (terminal or agent). Agents see every member as a subfolder.
5. **Follow state.** The project's rows are its root (main) and one row per
   task. A task row shows the status of agents in the task folder, the note
   or branch, and a second line of member chips: repository name with its
   uncommitted, unpushed, pull request, merged and open pane marks, and the
   status of an agent working inside that member. Clicking the row opens the task folder; clicking a
   chip opens that member worktree; right-clicking a chip opens the existing
   worktree menu (diff, review, update, merge and clean, delete).
6. **Grow a task.** "Add repository..." on a task creates the branch in a
   further member inside the same task folder.
7. **Finish.** "Delete worktrees..." on a task confirms with every member's
   blockers (uncommitted files, unpushed commits, open pull request), then
   deletes each member worktree and branch with the existing trash-based
   deletion, closes terminals in the task folder, removes chda's generated
   files and removes the folder when it is empty. Other files are kept and
   named in a notification.

## Behaviour details

### Creation

Creation validates everything before running git: a non-empty selection,
a task folder that does not exist yet, unique member folder names and a
branch name. Members are created in order with the existing
`create_worktree` (a new branch from the member's HEAD, or a checkout of an
existing local branch). If a member fails, chda rolls back what this run
created: it removes those worktrees, deletes only the branches this run
created, removes the task folder when empty and reports the failing
repository. The note is saved as each member branch's description.

### Agent guidance files

Codex reads `AGENTS.md` from the git root down to the working directory and,
outside a repository, only in the working directory
([Codex docs](https://learn.chatgpt.com/docs/agent-configuration/agents-md#how-codex-discovers-guidance)).
Claude Code loads `CLAUDE.md` from the working directory at launch and a
subfolder's `CLAUDE.md` once it reads a file there
([Claude Code memory](https://code.claude.com/docs/en/memory.md)). So an
agent started in a task folder does not know at launch that it holds
several repositories. chda writes `AGENTS.md` (each member folder and the
repository it belongs to, the branch, "run git inside each folder", "read
each repository's own instructions first", and the task note) and
`CLAUDE.md` (`@AGENTS.md`) in the task folder. Both start with a chda
marker; chda rewrites them when members or the note change and never
touches a file whose marker was removed. They are outside every repository,
so they are never committed.

### Preparation (ADR 0018)

Each member runs its own repository's approved preparation plan in its
member worktree, with the existing per-repository consent and gates. The
task folder's terminal or agent opens only after every member's preparation
succeeded or was explicitly skipped; a failed member keeps the task blocked
exactly as a single worktree is today.

### Status, sessions and restore

All state in chda is attached to the worktree whose path is the longest
prefix of a pane's or session's directory. The task folder becomes such a
worktree entry of the multi-repo project, so a pane in the task folder
belongs to the task, a pane in `task/api` to the member, and a pane in the
project root to its main row, with no new routing. Sessions rows, the title
bar, "Open in", notifications and session restore use the task's note or
branch and the project name. Claude Code keys transcripts by the launch
directory ([sessions](https://code.claude.com/docs/en/sessions.md)), so
indexing a task folder like any worktree finds its conversations.

### Refresh and persistence

The config stores only the project and its members:

```toml
repos = ["/w/acme", "/w/acme/api", "/w/acme/web"]

[multi-repo-projects."/w/acme"]
repos = ["/w/acme/api", "/w/acme/web"]
```

Tasks are derived, not stored: after a member repository refreshes, every
member worktree on branch `b` whose path is
`worktree_path(project root, b)/<member folder>` belongs to the task folder
`worktree_path(project root, b)`. Worktrees created or deleted outside chda
therefore appear and disappear by themselves, and nothing can drift.

### MCP

`create_worktree` from a multi-repo project or task folder answers that
multi-repo worktrees are created in the app for now; from inside a member
worktree it creates a worktree of that repository as before.
`list_worktrees` adds a `members` list to each task folder; the other tools
work unchanged. A `repos` argument is a follow-up.

## Structure

| Crate | Change |
|---|---|
| `chda-config` | `multi-repo-projects` map; validation of members (registered, unique folder names) |
| `chda-core` | Project kind on `RepoEntry`; task derivation; multi-repo create with rollback, add member, delete; guidance file writer |
| `chda-git` | none beyond existing worktree and branch calls |
| `chda-ui` | Folder prompt choice, members sheet, multi-repo creation sheet, task rows with member chips, task menu, preparation gate across members, MCP reply for a multi-repo cwd |
| `chda-agents` | none: the MCP requests are unchanged |

`chda-core` stays free of GPUI, libghostty and gix. No new dependency.

## Risks

- Claude Code documents that a git repository nested in a trusted folder
  can show its own trust dialog
  ([permissions](https://code.claude.com/docs/en/permissions.md)). Native
  review records what the installed Claude Code does in a task folder.
- Codex's `workspace-write` sandbox makes the task folder writable, but
  member `.git` data lives in the main checkouts. Commits need approval, as
  they already do for single worktrees.
- N members multiply disk use and preparation time; the sheet shows the
  repository count and destination before anything runs.

## Alternatives considered

| Option | Why not chosen |
|---|---|
| Launch agents with `--add-dir` for the other repositories | Agent-specific flags; shells, editors and "Open in" gain nothing; status belongs to one repository; resumes must replay flags; still needs N worktrees |
| Task folder of symlinks to the usual per-repository worktrees | Sandboxes and permission rules resolve real paths, so writes through links fall outside the task folder |
| Open N tabs together as a session group | The user still drives N sessions |
| Meta repository or submodules | Changes the user's repositories |

## Acceptance

See `test-plan.json`. A decision record (ADR 0025) records the on-disk task
folder layout. `docs/product-features.json`, the architecture summary and
generated README and Pages are updated in the same pull request.
