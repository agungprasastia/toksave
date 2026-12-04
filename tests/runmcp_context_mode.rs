//! Regression tests for #56: `toksave runmcp --agent <id> context-mode`
//! must start context-mode 2.x's MCP server, not print its CLI usage.
//!
//! A fake `context-mode` stands in for the real binary: it answers
//! `--version` from `$TOKSTEST_CM_VERSION`, logs every invocation's argv to
//! `$TOKSTEST_CM_ARGV`, and replies to one JSON-RPC line on stdin with an
//! `initialize` result, like a stdio MCP server.
//!
//! The fake is a POSIX shell script on Unix and a `context-mode.cmd` batch
//! file on Windows: an extensionless `#!/bin/sh` script cannot be spawned
//! on Windows (CreateProcess returns error 193, "%1 is not a valid Win32
//! application"), which failed all three tests in this file on
//! windows-latest while they passed on ubuntu/macOS.

mod common;

use common::setup;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_toksave"))
}

fn run_cmd(args: &[&str], stdin: &str) -> (i32, String, String) {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn toksave");
    if let Some(mut s) = child.stdin.take() {
        let _ = s.write_all(stdin.as_bytes());
    }
    let out = child.wait_with_output().expect("wait toksave");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;

/// Install a fake `context-mode` on PATH. Returns the argv log path; the
/// guard restores the env vars it touched when dropped.
///
/// On Windows the fake is `context-mode.cmd` (found via PATHEXT by the
/// same `find_binary` lookup production uses for npm `.cmd` shims); on
/// Unix it is an executable `context-mode` shell script.
fn install_fake_context_mode(root: &std::path::Path, version: &str) -> (PathBuf, FakeCmGuard) {
    let fake_bin = root.join("fakebin");
    std::fs::create_dir_all(&fake_bin).unwrap();
    // On Windows the fake must be a `.cmd` batch file: an extensionless
    // `#!/bin/sh` script cannot be spawned there (CreateProcess error 193),
    // so `runmcp` would report "failed to start MCP server" and exit 1.
    #[cfg(windows)]
    let script = fake_bin.join("context-mode.cmd");
    #[cfg(not(windows))]
    let script = fake_bin.join("context-mode");
    #[cfg(windows)]
    std::fs::write(
        &script,
        "@echo off\r\n\
         if \"%~1\"==\"\" (echo.>>\"%TOKSTEST_CM_ARGV%\") else (echo %*>>\"%TOKSTEST_CM_ARGV%\")\r\n\
         if \"%~1\"==\"--version\" (\r\n\
         echo %TOKSTEST_CM_VERSION%\r\n\
         exit /b 0\r\n\
         )\r\n\
         set /p line=\r\n\
         echo {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"serverInfo\":{\"name\":\"context-mode\",\"version\":\"2.1.7\"}}}\r\n",
    )
    .unwrap();
    #[cfg(not(windows))]
    std::fs::write(
        &script,
        r#"#!/bin/sh
echo "$@" >> "$TOKSTEST_CM_ARGV"
if [ "$1" = "--version" ]; then
  printf '%s\n' "$TOKSTEST_CM_VERSION"
  exit 0
fi
read line
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"context-mode","version":"2.1.7"}}}'
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let argv_log = root.join("cm-argv.log");
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let guard = FakeCmGuard {
        old_argv: std::env::var_os("TOKSTEST_CM_ARGV"),
        old_version: std::env::var_os("TOKSTEST_CM_VERSION"),
        old_path: old_path.clone(),
    };
    // Safe: serialized by setup()'s env lock, held for the whole test.
    unsafe {
        std::env::set_var("TOKSTEST_CM_ARGV", &argv_log);
        std::env::set_var("TOKSTEST_CM_VERSION", version);
        let mut parts = vec![fake_bin];
        parts.extend(std::env::split_paths(&old_path));
        std::env::set_var("PATH", std::env::join_paths(parts).unwrap());
    }
    (argv_log, guard)
}

struct FakeCmGuard {
    old_argv: Option<std::ffi::OsString>,
    old_version: Option<std::ffi::OsString>,
    old_path: std::ffi::OsString,
}

impl Drop for FakeCmGuard {
    fn drop(&mut self) {
        // Safe: serialized by setup()'s env lock, held for the whole test.
        unsafe {
            match &self.old_argv {
                Some(v) => std::env::set_var("TOKSTEST_CM_ARGV", v),
                None => std::env::remove_var("TOKSTEST_CM_ARGV"),
            }
            match &self.old_version {
                Some(v) => std::env::set_var("TOKSTEST_CM_VERSION", v),
                None => std::env::remove_var("TOKSTEST_CM_VERSION"),
            }
            std::env::set_var("PATH", &self.old_path);
        }
    }
}

fn argv_lines(log: &std::path::Path) -> Vec<String> {
    let raw = std::fs::read_to_string(log).unwrap_or_default();
    raw.lines().map(|l| l.to_string()).collect()
}

#[test]
fn runmcp_context_mode_v2_repro_starts_server_not_cli_usage() {
    let _env = setup();
    let (log, _fake) = install_fake_context_mode(&_env.root, "2.1.7");

    // The exact repro from #56, against a fake context-mode 2.x.
    let (code, stdout, _) = run_cmd(&["runmcp", "--agent", "devin", "context-mode"], INITIALIZE);
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    assert!(
        stdout.contains("\"serverInfo\""),
        "expected an MCP initialize result, got: {stdout}"
    );
    let lines = argv_lines(&log);
    assert!(
        lines.iter().any(|l| l == "server --agent devin"),
        "fake context-mode should have been launched as `server --agent devin`, argv log: {lines:?}"
    );
    assert!(
        !stdout.contains("Usage: context-mode"),
        "bare CLI usage must not leak through: {stdout}"
    );
}

#[test]
fn runmcp_context_mode_v1_keeps_bare_invocation() {
    let _env = setup();
    let (log, _fake) = install_fake_context_mode(&_env.root, "1.0.169");

    let (code, stdout, _) = run_cmd(&["runmcp", "--agent", "devin", "context-mode"], INITIALIZE);
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    assert!(stdout.contains("\"serverInfo\""));
    let lines = argv_lines(&log);
    assert!(
        lines.iter().any(|l| l.is_empty()),
        "v1 must be launched bare (no `server` arg), argv log: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("server")),
        "v1 must not gain a `server` arg, argv log: {lines:?}"
    );
}

#[test]
fn runmcp_context_mode_v1_new_config_args_are_stripped_to_bare() {
    let _env = setup();
    let (log, _fake) = install_fake_context_mode(&_env.root, "1.0.169");

    // P0 from the #64 review: a config written for v2 (`server --agent
    // <id>`) must not reach a v1 binary, which has no `server` subcommand.
    let (code, stdout, _) = run_cmd(
        &[
            "runmcp",
            "--agent",
            "devin",
            "context-mode",
            "server",
            "--agent",
            "devin",
        ],
        INITIALIZE,
    );
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    assert!(stdout.contains("\"serverInfo\""));
    let lines = argv_lines(&log);
    assert!(
        lines.iter().any(|l| l.is_empty()),
        "v1 must be launched bare (no `server` arg), argv log: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("server")),
        "v1 must not gain a `server` arg, argv log: {lines:?}"
    );
}

#[test]
fn runmcp_context_mode_unprobed_version_fails_closed_bare() {
    let _env = setup();
    // The version probe cannot establish a version (unparsable output):
    // runmcp must leave the argv untouched instead of assuming v2.
    let (log, _fake) = install_fake_context_mode(&_env.root, "unknown");

    let (code, stdout, _) = run_cmd(&["runmcp", "--agent", "devin", "context-mode"], INITIALIZE);
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    assert!(stdout.contains("\"serverInfo\""));
    let lines = argv_lines(&log);
    assert!(
        lines.iter().any(|l| l.is_empty()),
        "unprobed version must be launched bare, argv log: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("server")),
        "unprobed version must not gain a `server` arg, argv log: {lines:?}"
    );
}

#[test]
fn runmcp_context_mode_version_probe_is_cached() {
    let _env = setup();
    let (log, _fake) = install_fake_context_mode(&_env.root, "2.1.7");

    let (code, stdout, _) = run_cmd(&["runmcp", "--agent", "devin", "context-mode"], INITIALIZE);
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    // The fake binary now claims to be v1 — but the script file itself is
    // untouched, so its mtime is unchanged and the cached v2 probe must win.
    // Safe: serialized by setup()'s env lock, held for the whole test.
    unsafe {
        std::env::set_var("TOKSTEST_CM_VERSION", "1.0.169");
    }
    let (code, stdout, _) = run_cmd(&["runmcp", "--agent", "devin", "context-mode"], INITIALIZE);
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    let lines = argv_lines(&log);
    assert_eq!(
        lines.iter().filter(|l| *l == "--version").count(),
        1,
        "the version probe must run once, not on every invocation: {lines:?}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| *l == "server --agent devin")
            .count(),
        2,
        "both runs must use the cached v2 behaviour: {lines:?}"
    );
}

#[test]
fn runmcp_context_mode_v2_new_config_args_are_not_duplicated() {
    let _env = setup();
    let (log, _fake) = install_fake_context_mode(&_env.root, "2.1.7");

    // The argv toksave now writes into agent configs.
    let (code, stdout, _) = run_cmd(
        &[
            "runmcp",
            "--agent",
            "devin",
            "context-mode",
            "server",
            "--agent",
            "devin",
        ],
        INITIALIZE,
    );
    assert_eq!(code, 0, "runmcp should exit 0, stdout: {stdout}");
    assert!(stdout.contains("\"serverInfo\""));
    let lines = argv_lines(&log);
    assert!(
        lines.iter().any(|l| l == "server --agent devin"),
        "server args must pass through exactly once, argv log: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("--agent devin --agent")),
        "agent flag must not be duplicated, argv log: {lines:?}"
    );
}
