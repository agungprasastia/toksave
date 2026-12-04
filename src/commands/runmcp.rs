//! `toksave runmcp` — resolve an MCP server executable (bare tool name or
//! script path) and proxy execution, transparently routing Node shebang
//! scripts through `node`. Mirrors TS src/commands/runmcp.ts.

use crate::util::detect::{find_binary, find_binary_in, resolve_node};
use crate::util::paths;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// True when the file at `path` has a Node shebang (`#!/usr/bin/env node`
/// or any `#!...node[.exe]` line). Non-readable files are not Node scripts.
pub fn is_node_shebang_script(path: &Path) -> bool {
    let mut buf = [0u8; 64];
    let n = match fs::File::open(path).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => n,
        Err(_) => return false,
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    if head.starts_with("#!/usr/bin/env node") {
        return true;
    }
    for line in head.lines() {
        let Some(rest) = line.strip_prefix("#!") else {
            break;
        };
        if rest
            .split(['/', '\\', ' ', '\t'])
            .any(|w| matches!(w.trim_end_matches('\r'), "node" | "node.exe"))
        {
            return true;
        }
    }
    false
}

/// Expand PATH so GUI-launched agents (minimal env) still find node/npm tools.
/// Mutates process env `PATH`; returns the new PATH string.
pub fn ensure_tool_path() -> String {
    let home = paths::home();
    let mut extras: Vec<PathBuf> = vec![
        home.join(".local").join("bin"),
        home.join(".bun").join("bin"),
        home.join(".cargo").join("bin"),
    ];
    if !cfg!(windows) {
        extras.push(PathBuf::from("/usr/local/bin"));
        extras.push(PathBuf::from("/opt/homebrew/bin"));
    }
    // mise-managed node installs, newest version first
    let mise_node_root = home
        .join(".local")
        .join("share")
        .join("mise")
        .join("installs")
        .join("node");
    let node_bin = if cfg!(windows) { "node.exe" } else { "node" };
    if let Ok(rd) = fs::read_dir(&mise_node_root) {
        let mut bins: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path().join("bin"))
            .filter(|b| b.join(node_bin).is_file())
            .collect();
        bins.sort();
        bins.reverse();
        extras.extend(bins);
    }
    let mise_shims = home.join(".local").join("share").join("mise").join("shims");
    if mise_shims.is_dir() {
        extras.push(mise_shims);
    }

    let path_var = env::var_os("PATH").unwrap_or_default();
    let mut parts: Vec<PathBuf> = env::split_paths(&path_var).collect();
    for dir in extras {
        if !dir.as_os_str().is_empty() && !parts.contains(&dir) {
            parts.insert(0, dir);
        }
    }
    let next = env::join_paths(&parts)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    // Safe: called on the main thread before any worker threads spawn the child.
    unsafe { env::set_var("PATH", &next) };
    next
}

/// Bare tool name accepted from agent MCP configs: resolve through known user
/// bin dirs (GUI agents often lack mise/bun/cargo dirs on PATH).
pub fn resolve_mcp_executable(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    if p.is_absolute() || name.starts_with("./") || name.starts_with("../") {
        return p.exists().then(|| name.to_string());
    }
    if let Some(found) = find_binary(name) {
        return Some(found);
    }
    let home = paths::home();
    let extra = vec![
        paths::local_bin(),
        paths::local_bin()
            .join("..")
            .join("share")
            .join("mise")
            .join("shims"),
        home.join(".bun").join("bin"),
        home.join(".cargo").join("bin"),
    ];
    find_binary_in(name, &extra)
}

/// Pre-index: fire-and-forget `codegraph sync` when project has `.codegraph`.
fn pre_index_if_needed(project_root: &Path) {
    if env::var("TOKSAVE_TEST").is_ok() {
        return;
    }
    let Some(bin) = resolve_mcp_executable("codegraph").or_else(|| find_binary("codegraph")) else {
        return;
    };
    if !project_root.join(".codegraph").exists() {
        return;
    }
    let _ = Command::new(bin)
        .arg("sync")
        .current_dir(project_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Split out the FIRST `--agent <id>` flag (the runmcp-level one). Returns
/// (agent, remaining args). Any later `--agent <id>` pair belongs to the
/// child command and must be preserved: context-mode v2 needs its own
/// `--agent` after `server`, so stripping every occurrence would silently
/// drop it from `runmcp --agent devin context-mode server --agent devin`.
pub fn parse_agent_flag(args: &[String]) -> (String, Vec<String>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut agent = String::new();
    let mut stripped = false;
    let mut i = 0;
    while i < args.len() {
        if !stripped && args[i] == "--agent" && i + 1 < args.len() {
            agent = args[i + 1].clone();
            stripped = true;
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    (agent, rest)
}

/// Parse the major version from `context-mode --version` output ("2.1.7").
/// Anchored on a semver pattern: the first digit run followed by `.` +
/// digit. A bare number with no dotted version after it (an error code, a
/// count, a year) is not a version and returns None.
pub fn parse_context_mode_major(output: &str) -> Option<u64> {
    let bytes = output.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                return output[start..i].parse().ok();
            }
            // Digit run with no `.` after it: not a version, keep scanning.
        } else {
            i += 1;
        }
    }
    None
}

/// How long `context-mode --version` may take before runmcp gives up on
/// version detection and leaves the argv untouched (fail closed — see
/// `context_mode_server_args`).
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Run `<exe> --version` and parse the major version. Returns None when the
/// probe fails, times out, or the output is unparsable — callers must fail
/// closed on None (leave the argv alone), never assume v2: defaulting an
/// unprovable probe to the v2 rewrite silently broke v1 installs whenever
/// the probe failed.
pub fn context_mode_major_version(exe: &str) -> Option<u64> {
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take();
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() > VERSION_PROBE_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
    let mut buf = String::new();
    if let Some(mut out) = stdout {
        let _ = out.read_to_string(&mut buf);
    }
    parse_context_mode_major(&buf)
}

/// Cache for the probed context-mode major version, keyed by the resolved
/// exe path + the target file's mtime: `context-mode --version` spawns
/// Node and can take up to `VERSION_PROBE_TIMEOUT`, so without a cache
/// every runmcp invocation pays that probe. A stale entry (different path
/// or mtime, e.g. after an npm upgrade) is ignored and the version is
/// re-probed. Probe failures are never cached — a transient failure must
/// not pin an unknown version. Best-effort throughout: any cache I/O
/// error just means the next invocation re-probes. (`fs::metadata`
/// follows symlinks, so an npm shim's cache entry tracks the real
/// binary's mtime, not the shim's.)
fn version_cache_path() -> PathBuf {
    paths::cache_dir().join("context-mode-version.json")
}

fn read_cached_major(exe: &str, cache_path: &Path) -> Option<u64> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if value.get("exe").and_then(|v| v.as_str()) != Some(exe) {
        return None;
    }
    let mtime = fs::metadata(exe).ok()?.modified().ok()?;
    let since = mtime.duration_since(std::time::UNIX_EPOCH).ok()?;
    if value.get("mtime_secs").and_then(|v| v.as_u64()) != Some(since.as_secs())
        || value.get("mtime_nanos").and_then(|v| v.as_u64())
            != Some(u64::from(since.subsec_nanos()))
    {
        return None;
    }
    value.get("major").and_then(|v| v.as_u64())
}

fn write_cached_major(exe: &str, cache_path: &Path, major: u64) {
    let Ok(mtime) = fs::metadata(exe).and_then(|m| m.modified()) else {
        return;
    };
    let Ok(since) = mtime.duration_since(std::time::UNIX_EPOCH) else {
        return;
    };
    let value = serde_json::json!({
        "exe": exe,
        "mtime_secs": since.as_secs(),
        "mtime_nanos": since.subsec_nanos(),
        "major": major,
    });
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(cache_path, value.to_string());
}

/// Probe the context-mode major version, cached by exe path + mtime (see
/// `read_cached_major`). Returns None when the version cannot be
/// established — callers must fail closed on None, never assume v2.
pub fn cached_context_mode_major_version(exe: &str) -> Option<u64> {
    let cache_path = version_cache_path();
    if let Some(major) = read_cached_major(exe, &cache_path) {
        return Some(major);
    }
    let major = context_mode_major_version(exe)?;
    write_cached_major(exe, &cache_path, major);
    Some(major)
}

/// True when the requested tool (as typed, or as resolved) is context-mode.
fn is_context_mode_request(requested: &str, exe: &str) -> bool {
    [requested, exe].iter().any(|cand| {
        let base = cand.replace('\\', "/");
        let base = base.rsplit('/').next().unwrap_or(&base);
        let base = base
            .strip_suffix(".exe")
            .or_else(|| base.strip_suffix(".cmd"))
            .unwrap_or(base);
        base.eq_ignore_ascii_case("context-mode")
    })
}

/// Strip the v2 form from child args, restoring the bare v1 form: a
/// leading `server`/`mcp` token and any `--agent <id>` pair are removed.
/// v1 serves MCP from a bare invocation, so a config written for v2
/// (`server --agent <id>`) must not reach a v1 binary — it has no `server`
/// subcommand and would fail to start.
fn strip_context_mode_v2_form(args: &[String]) -> Vec<String> {
    let mut rest = args;
    if matches!(
        rest.first().map(String::as_str),
        Some("server") | Some("mcp")
    ) {
        rest = &rest[1..];
    }
    let mut out = Vec::with_capacity(rest.len());
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--agent" {
            // Skip the flag and its value (or a dangling flag at the end).
            i += 2;
        } else {
            out.push(rest[i].clone());
            i += 1;
        }
    }
    out
}

/// Rewrite the args passed to a context-mode child (the argv after the
/// `context-mode` tool name itself) so context-mode 2.x actually serves
/// MCP: a bare `context-mode` prints CLI usage and exits in v2, which needs
/// `context-mode server --agent <id>` (alias `mcp`).
/// - v1 (`version_major == Some(1)`): restore the bare form — strip a
///   leading `server`/`mcp` token and any `--agent <id>` pair, so a
///   config written for v2 does not break a v1 install.
/// - Unknown version (`None`, probe failed/timed out/unparsable): fail
///   closed and leave the args untouched. Defaulting to the v2 rewrite
///   here silently broke v1 installs whenever the probe failed, so an
///   unprovable version must not rewrite anything (a v2 install then
///   fails loudly with CLI usage instead of starting, rather than a v1
///   install breaking silently).
/// - v2: `server` is prepended unless the first arg is already
///   `server`/`mcp`, and `--agent <id>` is appended when the runmcp-level
///   agent is known and the child args don't already carry one.
///   Existing configs written before this fix (bare
///   `runmcp [--agent <id>] context-mode`) keep working through this.
pub fn context_mode_server_args(
    agent: &str,
    args: &[String],
    version_major: Option<u64>,
) -> Vec<String> {
    match version_major {
        Some(1) => strip_context_mode_v2_form(args),
        None => args.to_vec(),
        Some(_) => {
            let mut out = args.to_vec();
            if !matches!(
                out.first().map(String::as_str),
                Some("server") | Some("mcp")
            ) {
                out.insert(0, "server".to_string());
            }
            if !agent.is_empty() && !out.iter().any(|a| a == "--agent") {
                out.push("--agent".to_string());
                out.push(agent.to_string());
            }
            out
        }
    }
}

const USAGE: &str = "Usage: toksave runmcp [--agent <id>] <script_path|tool> [args...]";

/// Run `toksave runmcp ...`. Blocks until the child exits; returns its code.
pub fn run(args: &[String]) -> i32 {
    ensure_tool_path();
    if args.is_empty() {
        eprintln!("{USAGE}");
        return 1;
    }
    let (agent, args) = parse_agent_flag(args);

    // Pre-index: auto sync per-project codegraph index when present.
    if let Ok(cwd) = env::current_dir() {
        let root = crate::commands::hooks::agy::find_project_dir(&cwd);
        pre_index_if_needed(&root);
    }

    let Some(requested) = args.first() else {
        eprintln!("{USAGE}");
        return 1;
    };

    let mut exe = resolve_mcp_executable(requested).unwrap_or_else(|| requested.clone());
    let mut cmd_args: Vec<String> = args[1..].to_vec();

    // Bare name lookup fallback when resolution returned the raw name.
    let p = Path::new(&exe);
    if !p.is_absolute()
        && !exe.contains('/')
        && !exe.contains('\\')
        && let Some(found) = find_binary(&exe).or_else(|| find_binary_in(&exe, &[]))
    {
        exe = found;
    }

    if !Path::new(&exe).exists() && find_binary(&exe).is_none() {
        eprintln!("Error: MCP executable not found: {requested}");
        eprintln!(
            "Install the tool (e.g. npm i -g @colbymchenry/codegraph context-mode) and ensure PATH includes its bin dir."
        );
        return 1;
    }

    // context-mode 2.x: a bare invocation prints CLI usage and exits instead
    // of serving MCP, so normalize legacy `runmcp [--agent <id>] context-mode`
    // argv to `context-mode server --agent <id>` (v1 keeps the bare form).
    // The version probe is cached by exe path + mtime, and an unprovable
    // version leaves the argv untouched (fail closed) rather than assuming v2.
    if is_context_mode_request(requested, &exe) {
        let version = cached_context_mode_major_version(&exe);
        cmd_args = context_mode_server_args(&agent, &cmd_args, version);
    }

    if Path::new(&exe).is_file() && is_node_shebang_script(Path::new(&exe)) {
        cmd_args.insert(0, exe.clone());
        match resolve_node() {
            Some(node) => exe = node,
            None => {
                eprintln!("Error: Could not find 'node' executable on PATH to run MCP server.");
                return 1;
            }
        }
    }

    let mut child = match Command::new(&exe)
        .args(&cmd_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: failed to start MCP server: {e}");
            return 1;
        }
    };

    // Proxy child stdout to our stdout in a thread.
    let pump = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut sink = std::io::stdout();
            let _ = std::io::copy(&mut out, &mut sink);
        })
    });

    let status = match child.wait() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error: failed to start MCP server: {e}");
            return 1;
        }
    };
    if let Some(h) = pump {
        let _ = h.join();
    }
    status.code().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    #[test]
    fn parse_agent_flag_strips_only_the_first_occurrence() {
        // Regression test for #56: the second `--agent` belongs to the
        // context-mode child (`server --agent <id>`) and must survive.
        let (agent, rest) = parse_agent_flag(&s(&[
            "--agent",
            "devin",
            "context-mode",
            "server",
            "--agent",
            "devin",
        ]));
        assert_eq!(agent, "devin");
        assert_eq!(rest, s(&["context-mode", "server", "--agent", "devin"]));
    }

    #[test]
    fn parse_agent_flag_without_flag_is_identity() {
        let (agent, rest) = parse_agent_flag(&s(&["codegraph", "serve", "--mcp"]));
        assert_eq!(agent, "");
        assert_eq!(rest, s(&["codegraph", "serve", "--mcp"]));
    }

    #[test]
    fn context_mode_v2_legacy_bare_args_gain_server_and_agent() {
        // The exact repro from #56: `runmcp --agent devin context-mode`.
        assert_eq!(
            context_mode_server_args("devin", &[], Some(2)),
            s(&["server", "--agent", "devin"])
        );
    }

    #[test]
    fn context_mode_unknown_version_leaves_args_untouched() {
        // Fail closed: an unprovable version (probe failed, timed out, or
        // unparsable output) must not rewrite anything. Defaulting to v2
        // here silently broke v1 installs whenever the probe failed.
        assert_eq!(
            context_mode_server_args("devin", &[], None),
            Vec::<String>::new()
        );
        assert_eq!(
            context_mode_server_args("devin", &s(&["server", "--agent", "devin"]), None),
            s(&["server", "--agent", "devin"])
        );
    }

    #[test]
    fn context_mode_v1_new_config_args_are_stripped_to_bare() {
        // P0 from the #64 review: a config written for v2 (`server
        // --agent <id>`) must not reach a v1 binary, which has no `server`
        // subcommand — restore the bare form instead.
        assert_eq!(
            context_mode_server_args("devin", &s(&["server", "--agent", "devin"]), Some(1)),
            Vec::<String>::new()
        );
        // The `mcp` alias is stripped the same way.
        assert_eq!(
            context_mode_server_args("devin", &s(&["mcp", "--agent", "devin"]), Some(1)),
            Vec::<String>::new()
        );
        // Bare v1 stays bare, with or without a stray `--agent` pair.
        assert_eq!(
            context_mode_server_args("devin", &[], Some(1)),
            Vec::<String>::new()
        );
        assert_eq!(
            context_mode_server_args("devin", &s(&["--agent", "devin"]), Some(1)),
            Vec::<String>::new()
        );
        // Anything else is preserved.
        assert_eq!(
            context_mode_server_args("devin", &s(&["server", "--foo", "bar"]), Some(1)),
            s(&["--foo", "bar"])
        );
    }

    #[test]
    fn context_mode_v2_args_without_agent_gain_server_only() {
        // Legacy agent-less configs (Claude/Copilot/Opencode): `server`
        // without `--agent` still handshakes (verified against 2.2.6).
        assert_eq!(context_mode_server_args("", &[], Some(2)), s(&["server"]));
    }

    #[test]
    fn context_mode_v2_already_server_args_are_untouched() {
        assert_eq!(
            context_mode_server_args("devin", &s(&["server", "--agent", "devin"]), Some(2)),
            s(&["server", "--agent", "devin"])
        );
        // The `mcp` alias is accepted as-is.
        assert_eq!(
            context_mode_server_args("devin", &s(&["mcp", "--agent", "devin"]), Some(2)),
            s(&["mcp", "--agent", "devin"])
        );
        // A child-side `--agent` is kept, not duplicated.
        assert_eq!(
            context_mode_server_args("devin", &s(&["--agent", "devin"]), Some(2)),
            s(&["server", "--agent", "devin"])
        );
    }

    #[test]
    fn context_mode_v1_bare_args_are_untouched() {
        assert_eq!(
            context_mode_server_args("devin", &[], Some(1)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn parse_context_mode_major_reads_first_number() {
        assert_eq!(parse_context_mode_major("2.1.7\n"), Some(2));
        assert_eq!(parse_context_mode_major("1.0.169"), Some(1));
        assert_eq!(parse_context_mode_major("v2.2.6"), Some(2));
        assert_eq!(parse_context_mode_major(""), None);
        assert_eq!(parse_context_mode_major("unknown"), None);
    }

    #[test]
    fn parse_context_mode_major_is_anchored_on_semver() {
        // A version reported with a name or prefix still parses.
        assert_eq!(parse_context_mode_major("context-mode 2.2.6\n"), Some(2));
        assert_eq!(parse_context_mode_major("version 10.2.3"), Some(10));
        // A bare number with no dotted version after it is not a version:
        // an error code, a count, or a date must not be mistaken for one.
        assert_eq!(parse_context_mode_major("error 404: not found"), None);
        assert_eq!(parse_context_mode_major("2"), None);
        assert_eq!(parse_context_mode_major("2026-12-04"), None);
        // The first semver-looking run wins, not a later one.
        assert_eq!(parse_context_mode_major("build 7, version 3.0.1"), Some(3));
    }

    #[test]
    fn version_cache_round_trip_is_keyed_by_exe_and_mtime() {
        let dir =
            std::env::temp_dir().join(format!("toksave-version-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("context-mode");
        std::fs::write(&exe, "#!/bin/sh\necho 2.2.6\n").unwrap();
        let cache_path = dir.join("context-mode-version.json");
        let exe_str = exe.to_string_lossy().into_owned();

        // No entry yet.
        assert_eq!(read_cached_major(&exe_str, &cache_path), None);
        // Write + read back. This file is not executable, so a real probe
        // would return None — a hit here proves the cache is consulted.
        write_cached_major(&exe_str, &cache_path, 2);
        assert_eq!(read_cached_major(&exe_str, &cache_path), Some(2));
        // A different exe path does not hit the entry.
        assert_eq!(
            read_cached_major(&dir.join("other").to_string_lossy(), &cache_path),
            None
        );
        // A stale entry (mtime no longer matches the file) is ignored.
        std::fs::write(
            &cache_path,
            serde_json::json!({
                "exe": exe_str,
                "mtime_secs": 0,
                "mtime_nanos": 0,
                "major": 2,
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(read_cached_major(&exe_str, &cache_path), None);
        // Corrupt cache is ignored, not fatal.
        std::fs::write(&cache_path, "not json").unwrap();
        assert_eq!(read_cached_major(&exe_str, &cache_path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
