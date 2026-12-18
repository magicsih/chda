//! Git access for the sidebar (ADR-0003): gix for reads, the `git` binary
//! for writes (worktree add/remove, merge, branch delete).

mod cli;
mod history;
pub use history::{CommitHistory, CommitInfo, CommitRef, CommitRefKind, HistoryPage};
mod read;

pub use cli::{
    DiffStat, MergeOutcome, PullMode, UpstreamState, add_worktree, branch_descriptions,
    branches_merged_into, current_branch, default_branch, delete_branch, diff_stat,
    fetch_default_branch, fetch_upstream, has_local_branch, init, local_branches, merge_into,
    merge_target, patch_merged, pull_upstream, purge_trash, remove_worktree, resolve,
    set_branch_description, trash_worktree,
};
pub use read::{
    GitStatus, RemoteInfo, WorktreeInfo, list_worktrees, main_worktree, remotes, status,
    worktree_root,
};

mod preparation;
mod review_diff;
pub use preparation::{repository_directory, validate_preparation_sources};
pub use review_diff::{
    DiffFile, DiffLine, DiffLineKind, ReviewDiff, parse_review_diff, review_base_command,
    review_diff_command,
};
