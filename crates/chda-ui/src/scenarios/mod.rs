//! Headless scenario tests: a real `WorkspaceView` in GPUI's test platform,
//! driven by key bindings, typed input, actions and agent hook events, with
//! real shells and git repositories under a temporary home. See
//! docs/testing.md for the list and what each covers.

mod agent_launch;
mod agent_restart;
mod agents;
mod attention;
mod children;
mod closing;
mod commands;
mod config;
mod diagrams;
mod diff;
mod diff_review;
mod distinct_parent_child_status;
mod folders;
mod git_graph;
mod handoff_sound;
mod harness;
mod identicons;
mod idle_agents;
mod input;
mod lifecycle;
mod mcp;
mod menus;
mod mouse;
mod moves;
mod multi_repo;
mod navigation;
mod notifications;
mod palette;
mod paths;
mod preparation;
mod project_archiving;
mod project_sections;
mod project_sorting;
mod pull_requests;
mod quota;
mod redraw;
mod release;
mod reorder;
mod restore;
mod search;
mod session_sorting;
mod sessions;
mod sharing;
mod sidebar;
mod sidebar_interactions;
mod starred;
mod workspace;
mod worktrees;

mod session_shortcuts;

mod quick_open;
mod reopen;
