//! The MCP server marspot injects into every claude is not work.

use super::*;

/// A process leading its own group, as each Bash tool command does.
fn row(pid: i32, ppid: i32, comm: &str) -> pidtree::ProcRow {
    grouped(pid, ppid, comm, pid)
}

/// A process in `pgid`'s group, as the servers claude starts are in its.
fn grouped(pid: i32, ppid: i32, comm: &str, pgid: i32) -> pidtree::ProcRow {
    pidtree::ProcRow {
        pid,
        ppid,
        comm: comm.into(),
        start_unix: 0,
        start_us: 0,
        pgid,
        tty_dev: 1,
        tty_fg_pgid: 1,
        status: libc::SSLEEP,
        execed: true,
    }
}

const CLAUDE: i32 = 100;

/// The children a live claude pane was seen with: marspot's own MCP
/// server, two more MCP servers and a language server.
fn resting() -> Vec<pidtree::ProcRow> {
    vec![
        row(CLAUDE, 1, "claude"),
        grouped(101, CLAUDE, "marspot-peer", CLAUDE),
        grouped(102, CLAUDE, "madcawl-mcp", CLAUDE),
        grouped(103, CLAUDE, "smix-mcp", CLAUDE),
        grouped(104, CLAUDE, "rust-analyzer", CLAUDE),
    ]
}

fn work(rows: Vec<pidtree::ProcRow>) -> Vec<String> {
    let mut w = work_in_flight(CLAUDE, &pidtree::ProcTable::from_rows(rows));
    w.sort();
    w
}

#[test]
fn a_claude_whose_only_children_are_mcp_servers_including_marspot_peer_is_idle() {
    assert_eq!(work(resting()), Vec::<String>::new());
    assert!(is_resting_helper(&grouped(101, CLAUDE, "marspot-peer", CLAUDE), false));
}

#[test]
fn a_marspot_peer_cli_call_execd_in_place_of_the_bash_tools_shell_is_work() {
    // `exec marspot-peer pane wait …` leaves it a direct child of claude,
    // leading its own process group
    let mut rows = resting();
    rows.push(row(108, CLAUDE, "marspot-peer"));
    assert_eq!(work(rows), ["marspot-peer"]);
}

#[test]
fn a_command_under_claudes_shell_is_work_beside_marspot_peer() {
    let mut rows = resting();
    rows.push(row(105, CLAUDE, "zsh"));
    rows.push(row(106, 105, "sleep"));
    assert_eq!(work(rows), ["sleep", "zsh"]);
}

#[test]
fn a_marspot_peer_cli_call_through_the_bash_tool_is_work() {
    // `marspot-peer pane wait …` run by the Bash tool sits under claude's shell
    let mut rows = resting();
    rows.push(row(105, CLAUDE, "zsh"));
    rows.push(grouped(106, 105, "marspot-peer", 105));
    assert_eq!(work(rows), ["zsh"]);
}

#[test]
fn a_job_under_a_shell_under_marspot_peer_is_still_work() {
    // the server spawns nothing, but if a shell under it ever ran a
    // command it would count: only a helper's direct children ride along
    let mut rows = resting();
    rows.push(row(105, 101, "zsh"));
    rows.push(row(106, 105, "sleep"));
    assert_eq!(work(rows), ["sleep"]);
}

#[test]
fn only_the_exact_name_marspot_peer_is_excused() {
    for comm in ["marspot-peerx", "marspot", "marspot-shell"] {
        let mut rows = resting();
        rows.push(grouped(107, CLAUDE, comm, CLAUDE));
        assert_eq!(work(rows), [comm], "{comm}");
    }
}
