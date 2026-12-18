# 0025: Multi-repo worktrees share one task folder

Status: accepted with the [approved design](../design/2026-12-18-multi-repo-projects/design.md).

A change in a multi-repository or microservice product spans several
repositories, but a chda worktree belongs to one repository, so one agent
session could only see one of them.

A multi-repo project is a folder registered in `repos` with an entry under
`[multi-repo-projects]` that lists its member repositories. A worktree of the
project is a task folder at the project's worktree path for the branch, by
default `{parent}/{project}.worktrees/{branch}`. It holds one ordinary git
worktree per member, named after the member's folder, all on the same branch:

```text
acme.worktrees/feat-login/
  AGENTS.md   CLAUDE.md
  api/        worktree of acme/api on feat-login
  web/        worktree of acme/web on feat-login
```

Tasks are derived, not stored: a member worktree on branch `b` at
`task_path(b)/<member folder>` belongs to that task. Branches, notes and
worktrees made or removed outside chda therefore show up as they are, and
there is no second record to repair. Task folders are rows of the project, so
panes, agent hooks, sessions, the title bar and restore keep attaching to the
row with the longest matching path: an agent in the task folder belongs to the
task, one inside `api/` to that repository's worktree.

Codex reads `AGENTS.md` only from the git root down to its working folder and,
outside a repository, from that folder alone; Claude Code reads `CLAUDE.md`
from its launch folder and ancestors. chda writes both into the task folder,
with `CLAUDE.md` importing `AGENTS.md`, and only rewrites a file whose first
line is its marker. Removing the marker hands the file to the user.

Creation is all or nothing: a member that fails rolls back the worktrees and
branches this run made, and the task folder. Deletion removes each member
worktree and branch, then chda's files and the folder only when nothing else
is left. Preparation (ADR 0018) runs per member; the task folder waits until
each member's job is opened or skipped. MCP `create_worktree` refuses a
multi-repo project and points to the app.

Alternatives: launching agents with `--add-dir` keeps worktrees apart but
does not load the other repositories' guidance and differs per agent; a
folder of symlinks breaks tools that resolve real paths; a tab group per task
gives no single working folder; a meta repository with submodules changes the
user's repositories.
