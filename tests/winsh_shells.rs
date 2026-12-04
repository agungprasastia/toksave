//! Live spawn of a Windows shell token through cmd.exe, Windows PowerShell 5.1,
//! and PowerShell 7. Skipped on non-Windows; on Windows, pwsh is optional.

#[cfg(windows)]
mod windows_shells {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn writable_no_space_dir() -> Option<PathBuf> {
        for candidate in [r"C:\Windows\Temp", r"C:\Temp"] {
            let dir = PathBuf::from(candidate);
            let probe = dir.join("toksave-winsh-probe.tmp");
            if fs::write(&probe, b"ok").is_ok() {
                let _ = fs::remove_file(&probe);
                return Some(dir);
            }
        }
        None
    }

    fn run_line(program: &str, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(program).args(args).output();
        match out {
            Ok(o) => (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            ),
            Err(e) => (false, String::new(), e.to_string()),
        }
    }

    #[test]
    fn cmd_powershell5_and_pwsh_run_forward_slash_token() {
        let Some(dir) = writable_no_space_dir() else {
            panic!(
                "no writable directory without spaces (tried C:\\Windows\\Temp, C:\\Temp); \
                 cannot prove the .exe token runs"
            );
        };
        // Prove the real .exe token, not a .cmd shim: copy this test binary
        // and run it with `--list` (libtest prints test names and exits 0).
        let exe = dir.join("toksave-winsh-echo.exe");
        fs::copy(std::env::current_exe().expect("current test exe"), &exe)
            .expect("copy test binary");
        let token = toksave::util::winsh::shell_exe_token(&exe);
        assert!(
            token.contains('/'),
            "hook tokens use forward slashes: Git Bash (Devin's hook runner) treats backslashes as escapes (issue #55): {token}"
        );
        assert!(
            !token.contains('\\'),
            "no backslashes may reach a hook command string: {token}"
        );
        assert!(
            !token.contains('"') && !token.starts_with('&'),
            "unquoted forward-slash form is the token cmd + PS5 + pwsh + bash all run: {token}"
        );

        let line = format!("{token} --list");

        let (ok, stdout, stderr) = run_line("cmd.exe", &["/C", &line]);
        assert!(ok, "cmd.exe failed: {stderr}");
        assert!(
            stdout.contains("cmd_powershell5_and_pwsh_run_forward_slash_token"),
            "cmd.exe stdout: {stdout}"
        );

        let (ok, stdout, stderr) = run_line(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &line],
        );
        assert!(ok, "powershell.exe (5.1) failed: {stderr} stdout={stdout}");
        assert!(
            stdout.contains("cmd_powershell5_and_pwsh_run_forward_slash_token"),
            "powershell.exe stdout: {stdout}"
        );

        let (ok, stdout, stderr) = run_line(
            "pwsh",
            &["-NoProfile", "-NonInteractive", "-Command", &line],
        );
        if stderr.contains("not recognized") || stderr.contains("cannot find") {
            eprintln!("skip: pwsh (PowerShell 7) is not installed");
        } else {
            assert!(ok, "pwsh failed: {stderr} stdout={stdout}");
            assert!(
                stdout.contains("cmd_powershell5_and_pwsh_run_forward_slash_token"),
                "pwsh stdout: {stdout}"
            );
        }

        let _ = fs::remove_file(&exe);
    }
}

#[cfg(not(windows))]
#[test]
fn windows_shell_token_formatter_is_git_bash_safe() {
    // Formatter is OS-agnostic so Linux CI still locks the contract: forward
    // slashes only, because Git Bash treats backslashes as escapes (issue #55).
    let t = toksave::util::winsh::format_windows_shell_exe(
        r"C:\Users\me\AppData\Local\Programs\toksave\toksave.exe",
    );
    assert_eq!(t, "C:/Users/me/AppData/Local/Programs/toksave/toksave.exe");
    assert!(!t.contains('\\'));
    assert!(!t.starts_with('&'));
    assert!(!t.contains('\''));
}
