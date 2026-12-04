//! MCP wiring health. Key-exists is not enough: leftover `/$bunfs/` paths,
//! dead binaries, and wrong `runmcp` argv all count as unwired so
//! `toksave doctor --fix` will rewrite them.
//!
//! Backslash Windows paths are *not* stale: cmd.exe, Windows PowerShell 5.1,
//! and pwsh 7 all need them as the first token of a shell command. MCP argv
//! still uses `toksave_abs()` (forward slashes / CreateProcess).

use crate::registry::{AgentId, ToolId};
use crate::util::paths::toksave_abs;
use serde_json::Value;
use toml_edit::DocumentMut;

const CODEGRAPH_ARGS: &[&str] = &["runmcp", "codegraph", "serve", "--mcp"];

/// Expected `runmcp` argv for a toksave-managed context-mode entry (v2):
/// `toksave runmcp --agent <id> context-mode server --agent <id>`.
/// context-mode 2.x no longer serves MCP from a bare invocation — it prints
/// CLI usage and exits — so the `server` subcommand (alias `mcp`) is
/// required, with `--agent <id>` selecting the agent the server adapts to.
/// The runmcp-level `--agent` is stripped by `parse_agent_flag`; the second
/// one is passed through to the child (see `runmcp::parse_agent_flag`).
fn context_mode_args(agent: AgentId) -> &'static [&'static str] {
    match agent {
        AgentId::Claude => &[
            "runmcp",
            "--agent",
            "claude",
            "context-mode",
            "server",
            "--agent",
            "claude",
        ],
        AgentId::Copilot => &[
            "runmcp",
            "--agent",
            "copilot",
            "context-mode",
            "server",
            "--agent",
            "copilot",
        ],
        AgentId::Opencode => &[
            "runmcp",
            "--agent",
            "opencode",
            "context-mode",
            "server",
            "--agent",
            "opencode",
        ],
        AgentId::Cursor => &[
            "runmcp",
            "--agent",
            "cursor",
            "context-mode",
            "server",
            "--agent",
            "cursor",
        ],
        AgentId::Warp => &[
            "runmcp",
            "--agent",
            "warp",
            "context-mode",
            "server",
            "--agent",
            "warp",
        ],
        AgentId::Droid => &[
            "runmcp",
            "--agent",
            "droid",
            "context-mode",
            "server",
            "--agent",
            "droid",
        ],
        AgentId::Devin => &[
            "runmcp",
            "--agent",
            "devin",
            "context-mode",
            "server",
            "--agent",
            "devin",
        ],
        AgentId::Antigravity => &[
            "runmcp",
            "--agent",
            "antigravity",
            "context-mode",
            "server",
            "--agent",
            "antigravity",
        ],
        AgentId::Codex => &[
            "runmcp",
            "--agent",
            "codex",
            "context-mode",
            "server",
            "--agent",
            "codex",
        ],
    }
}

pub fn mcp_server_name(tool: ToolId) -> Option<&'static str> {
    match tool {
        ToolId::Codegraph => Some("codegraph"),
        ToolId::ContextMode => Some("context-mode"),
        _ => None,
    }
}

/// Expected `args` (or OpenCode command-array tail) for a toksave-managed MCP entry.
pub fn expected_runmcp_args(agent: AgentId, tool: ToolId) -> Option<&'static [&'static str]> {
    match (agent, tool) {
        (AgentId::Claude | AgentId::Copilot | AgentId::Opencode, ToolId::Codegraph) => {
            Some(CODEGRAPH_ARGS)
        }
        (AgentId::Claude | AgentId::Copilot | AgentId::Opencode, ToolId::ContextMode) => {
            Some(context_mode_args(agent))
        }
        (AgentId::Cursor, ToolId::Codegraph) => {
            Some(&["runmcp", "--agent", "cursor", "codegraph", "serve", "--mcp"])
        }
        (AgentId::Cursor, ToolId::ContextMode) => Some(context_mode_args(agent)),
        (AgentId::Warp, ToolId::Codegraph) => {
            Some(&["runmcp", "--agent", "warp", "codegraph", "serve", "--mcp"])
        }
        (AgentId::Warp, ToolId::ContextMode) => Some(context_mode_args(agent)),
        (AgentId::Droid, ToolId::Codegraph) => {
            Some(&["runmcp", "--agent", "droid", "codegraph", "serve", "--mcp"])
        }
        (AgentId::Droid, ToolId::ContextMode) => Some(context_mode_args(agent)),
        (AgentId::Devin, ToolId::Codegraph) => {
            Some(&["runmcp", "--agent", "devin", "codegraph", "serve", "--mcp"])
        }
        (AgentId::Devin, ToolId::ContextMode) => Some(context_mode_args(agent)),
        (AgentId::Antigravity, ToolId::Codegraph) => Some(&[
            "runmcp",
            "--agent",
            "antigravity",
            "codegraph",
            "serve",
            "--mcp",
        ]),
        (AgentId::Antigravity, ToolId::ContextMode) => Some(context_mode_args(agent)),
        (AgentId::Codex, ToolId::Codegraph) => {
            Some(&["runmcp", "--agent", "codex", "codegraph", "serve", "--mcp"])
        }
        (AgentId::Codex, ToolId::ContextMode) => Some(context_mode_args(agent)),
        _ => None,
    }
}

pub fn command_is_stale(command: &str) -> bool {
    command.replace('\\', "/").contains("/$bunfs/")
}

pub fn command_is_current_toksave(command: &str) -> bool {
    !command_is_stale(command) && command == toksave_abs()
}

/// Official `rtk init --auto-patch` writes `rtk hook <agent>` next to toksave's
/// `rtk-hook <agent>` wrapper. Both fire and commands become `rtk rtk …`.
pub fn command_is_native_rtk_hook(command: &str, agent: &str) -> bool {
    let native = format!("rtk hook {agent}");
    command.contains(&native)
}

pub fn json_entry_healthy(entry: &Value, expected_args: &[&str]) -> bool {
    if let Some(arr) = entry.get("command").and_then(|c| c.as_array()) {
        let parts: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
        if parts.is_empty() || !command_is_current_toksave(parts[0]) {
            return false;
        }
        return parts.get(1..).is_some_and(|tail| tail == expected_args);
    }
    let Some(cmd) = entry.get("command").and_then(|c| c.as_str()) else {
        return false;
    };
    if !command_is_current_toksave(cmd) {
        return false;
    }
    let args: Vec<&str> = entry
        .get("args")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    args.as_slice() == expected_args
}

pub fn json_tool_healthy(cfg: &Value, servers_key: &str, agent: AgentId, tool: ToolId) -> bool {
    let Some(name) = mcp_server_name(tool) else {
        return false;
    };
    let Some(expected) = expected_runmcp_args(agent, tool) else {
        return false;
    };
    cfg.get(servers_key)
        .and_then(|m| m.get(name))
        .is_some_and(|entry| json_entry_healthy(entry, expected))
}

pub fn toml_tool_healthy(doc: &DocumentMut, agent: AgentId, tool: ToolId) -> bool {
    let Some(name) = mcp_server_name(tool) else {
        return false;
    };
    let Some(expected) = expected_runmcp_args(agent, tool) else {
        return false;
    };
    let Some(servers) = doc.get("mcp_servers").and_then(|s| s.as_table_like()) else {
        return false;
    };
    let Some(server) = servers.get(name).and_then(|s| s.as_table_like()) else {
        return false;
    };
    let Some(cmd) = server.get("command").and_then(|c| c.as_str()) else {
        return false;
    };
    if !command_is_current_toksave(cmd) {
        return false;
    }
    let args: Vec<&str> = server
        .get("args")
        .and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    args.as_slice() == expected
}

/// Split an MCP entry into (command, args), accepting both the string
/// `command` + `args` array form and the argv-array `command` form.
pub fn mcp_entry_command_args(entry: &Value) -> Option<(String, Vec<String>)> {
    if let Some(arr) = entry.get("command").and_then(|c| c.as_array()) {
        let parts: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
        let first = parts.first()?;
        return Some((
            (*first).to_string(),
            parts[1..].iter().map(|s| (*s).to_string()).collect(),
        ));
    }
    let cmd = entry.get("command")?.as_str()?.to_string();
    let args: Vec<String> = entry
        .get("args")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some((cmd, args))
}

fn command_basename(command: &str) -> String {
    let base = command.replace('\\', "/");
    base.rsplit('/').next().unwrap_or(&base).to_lowercase()
}

/// True when a (command, args) pair launches context-mode v2's MCP server
/// directly, without toksave's runmcp proxy — i.e. the wiring
/// `context-mode setup` writes itself, or an equivalent hand-written entry:
/// - `context-mode server --agent <id>` (or the `mcp` alias), or
/// - `node <...>/server.mjs --agent <id>` (what `setup --agents codex`
///   writes into `~/.codex/config.toml`), or a bare `<...>/server.mjs`.
///
/// A bare `context-mode` with no subcommand is NOT native wiring: in v2 it
/// prints CLI usage and exits instead of serving MCP.
pub fn is_native_context_mode_launch(command: &str, args: &[String]) -> bool {
    if command_is_current_toksave(command) {
        return false;
    }
    let mut tokens: Vec<String> = vec![command.to_string()];
    tokens.extend(args.iter().cloned());
    // `node /path/to/server.mjs --agent <id>` (or server.mjs as the command).
    if tokens
        .iter()
        .any(|t| t.replace('\\', "/").ends_with("server.mjs"))
    {
        return true;
    }
    // `<context-mode> server ...` / `<context-mode> mcp ...`, including
    // behind `npx -y context-mode server ...`.
    for (i, token) in tokens.iter().enumerate() {
        let base = command_basename(token);
        if (base == "context-mode" || base == "context-mode.exe" || base == "context-mode.cmd")
            && let Some(next) = tokens.get(i + 1)
            && (next == "server" || next == "mcp")
        {
            return true;
        }
    }
    false
}

/// True when a JSON MCP config holds a native (non-toksave) context-mode v2
/// server entry under `servers_key` / `context-mode`.
pub fn json_context_mode_native_healthy(cfg: &Value, servers_key: &str) -> bool {
    cfg.get(servers_key)
        .and_then(|m| m.get("context-mode"))
        .and_then(mcp_entry_command_args)
        .is_some_and(|(cmd, args)| is_native_context_mode_launch(&cmd, &args))
}

/// True when a Codex-style TOML config holds a native context-mode v2 entry
/// under `[mcp_servers.context-mode]`.
pub fn toml_context_mode_native_healthy(doc: &DocumentMut) -> bool {
    let Some(server) = doc
        .get("mcp_servers")
        .and_then(|s| s.as_table_like())
        .and_then(|t| t.get("context-mode"))
        .and_then(|s| s.as_table_like())
    else {
        return false;
    };
    let Some(cmd) = server.get("command").and_then(|c| c.as_str()) else {
        return false;
    };
    let args: Vec<String> = server
        .get("args")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    is_native_context_mode_launch(cmd, &args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bunfs_command_is_unhealthy() {
        let entry = json!({
            "command": "/$bunfs/root/toksave",
            "args": ["runmcp", "codegraph", "serve", "--mcp"]
        });
        assert!(!json_entry_healthy(&entry, CODEGRAPH_ARGS));
    }

    #[test]
    fn current_toksave_with_matching_args_is_healthy() {
        let entry = json!({
            "command": toksave_abs(),
            "args": ["runmcp", "codegraph", "serve", "--mcp"]
        });
        assert!(json_entry_healthy(&entry, CODEGRAPH_ARGS));
    }

    #[test]
    fn wrong_args_are_unhealthy() {
        let entry = json!({
            "command": toksave_abs(),
            "args": ["npx", "codegraph"]
        });
        assert!(!json_entry_healthy(&entry, CODEGRAPH_ARGS));
    }

    #[test]
    fn bunfs_is_stale_even_with_backslashes() {
        assert!(command_is_stale(r"C:\$bunfs\root\toksave"));
        assert!(command_is_stale("/$bunfs/root/toksave"));
        assert!(!command_is_stale(r"C:\Users\me\toksave.exe"));
        assert!(!command_is_stale("C:/Users/me/toksave.exe"));
    }

    #[test]
    fn native_rtk_hook_does_not_match_toksave_wrapper() {
        assert!(command_is_native_rtk_hook("rtk hook claude", "claude"));
        assert!(!command_is_native_rtk_hook(
            &format!("{} rtk-hook claude", toksave_abs()),
            "claude"
        ));
    }

    #[test]
    fn context_mode_expected_args_use_v2_server_subcommand() {
        // Regression test for #56: bare `context-mode` prints CLI usage and
        // exits in v2 instead of serving MCP.
        for agent in [
            AgentId::Claude,
            AgentId::Copilot,
            AgentId::Opencode,
            AgentId::Cursor,
            AgentId::Warp,
            AgentId::Droid,
            AgentId::Devin,
            AgentId::Antigravity,
            AgentId::Codex,
        ] {
            let args = expected_runmcp_args(agent, ToolId::ContextMode)
                .expect("context-mode args for every agent");
            assert_eq!(args[0], "runmcp");
            assert!(
                args.contains(&"server"),
                "{agent:?} args lack `server`: {args:?}"
            );
            let pos = args.iter().position(|a| *a == "context-mode").unwrap();
            assert_eq!(args[pos + 1], "server", "{agent:?} args: {args:?}");
        }
    }

    #[test]
    fn native_context_mode_launch_forms() {
        // `context-mode server --agent <id>` (the v2 form from #56).
        assert!(is_native_context_mode_launch(
            "context-mode",
            &["server".into(), "--agent".into(), "devin".into()]
        ));
        // The `mcp` alias for `server`.
        assert!(is_native_context_mode_launch(
            "context-mode",
            &["mcp".into(), "--agent".into(), "codex".into()]
        ));
        // What `context-mode setup --agents codex` writes (verified live
        // against context-mode 2.2.6): node + server.mjs.
        assert!(is_native_context_mode_launch(
            "/usr/bin/node",
            &[
                "/usr/lib/node_modules/context-mode/server.mjs".into(),
                "--agent".into(),
                "codex".into(),
            ]
        ));
        // server.mjs as the command itself.
        assert!(is_native_context_mode_launch(
            "/usr/lib/node_modules/context-mode/server.mjs",
            &["--agent".into(), "codex".into()]
        ));
        // npx form.
        assert!(is_native_context_mode_launch(
            "npx",
            &[
                "-y".into(),
                "context-mode".into(),
                "server".into(),
                "--agent".into(),
                "devin".into(),
            ]
        ));
    }

    #[test]
    fn bare_context_mode_is_not_native_wiring() {
        // The exact broken form from #56: v2 prints CLI usage and exits.
        assert!(!is_native_context_mode_launch("context-mode", &[]));
        assert!(!is_native_context_mode_launch(
            "context-mode",
            &["--agent".into(), "devin".into()]
        ));
        // Toksave's own runmcp entry is managed wiring, not native wiring.
        assert!(!is_native_context_mode_launch(
            &toksave_abs(),
            &["runmcp".into(), "context-mode".into()]
        ));
        // Some other server entirely.
        assert!(!is_native_context_mode_launch(
            "codegraph",
            &["serve".into(), "--mcp".into()]
        ));
    }

    #[test]
    fn json_native_healthy_accepts_setup_written_codex_style_entry() {
        let cfg = json!({
            "mcpServers": {
                "context-mode": {
                    "command": "/usr/bin/node",
                    "args": ["/usr/lib/node_modules/context-mode/server.mjs", "--agent", "codex"]
                }
            }
        });
        assert!(json_context_mode_native_healthy(&cfg, "mcpServers"));
        let bare = json!({
            "mcpServers": {
                "context-mode": { "command": "context-mode", "args": [] }
            }
        });
        assert!(!json_context_mode_native_healthy(&bare, "mcpServers"));
    }

    #[test]
    fn toml_native_healthy_accepts_server_mjs_entry() {
        let mut doc: DocumentMut = "[mcp_servers.context-mode]\ncommand = \"/usr/bin/node\"\nargs = [\"/usr/lib/node_modules/context-mode/server.mjs\", \"--agent\", \"codex\"]\n"
            .parse()
            .unwrap();
        assert!(toml_context_mode_native_healthy(&doc));
        doc = "[mcp_servers.context-mode]\ncommand = \"context-mode\"\nargs = []\n"
            .parse()
            .unwrap();
        assert!(!toml_context_mode_native_healthy(&doc));
    }
}
