//! Windows shell command tokens for hook `command` strings and RTK rewrites
//! that the agent will run in the user's shell.
//!
//! Hook commands must survive Git Bash: Devin (and other agents on Windows)
//! execute hooks through bash, where an unquoted `\` is an escape character,
//! so `C:\Users\...\toksave.exe` collapses to `C:Users...` and fails with
//! exit 127 (issue #55). Forward slashes are therefore used for every token:
//! an unquoted forward-slash token works in Git Bash, cmd.exe, Windows
//! PowerShell 5.1, and PowerShell 7.
//!
//! Known limitation: when the path contains spaces and no 8.3 short name is
//! available, the token is double-quoted, which cmd and Git Bash run but
//! Windows PowerShell 5.1 does not (it needs `&` before a quoted program
//! path). That only bites installs under a path with spaces — e.g. a username
//! like `Jon Marien` — on machines with 8.3 short names disabled; the common
//! install path `%LOCALAPPDATA%\Programs\toksave` has no spaces, so its
//! token stays unquoted.
//!
//! MCP `command` fields are CreateProcess argv (see `toksave_abs()`). This
//! module is for *shell strings* only.

use std::path::Path;

/// Format `path` as the first token of a Windows shell command.
///
/// Rules (Git Bash + cmd.exe + powershell.exe 5.1 + pwsh 7):
/// - Use forward slashes. Bash treats backslashes as escapes, so a backslash
///   path is mangled before the program ever runs (exit 127); forward slashes
///   are accepted as path separators by all four shells.
/// - Do not prefix `&` (cmd's command separator) or use single quotes (cmd
///   treats them as literals).
/// - Unquoted when there is no whitespace (the only form all four shells run
///   as a program). Paths with spaces try the 8.3 short name; if that is
///   unavailable they are double-quoted (cmd/bash-safe; PowerShell still needs
///   `&` for quoted programs — short names avoid that).
pub fn format_windows_shell_exe(path: &str) -> String {
    let mut s = path.replace('\\', "/");
    if s.chars().any(char::is_whitespace)
        && let Some(short) = native_short_path(&s)
        && !short.chars().any(char::is_whitespace)
    {
        s = short.replace('\\', "/");
    }
    if s.chars().any(char::is_whitespace) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// First token for a hook/RTK shell string on this OS.
pub fn shell_exe_token(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        format_windows_shell_exe(&s)
    } else if s.chars().any(char::is_whitespace) {
        format!("\"{s}\"")
    } else {
        s.into_owned()
    }
}

/// True when `command` already starts with this executable token (either slash
/// style, quoted or not, plus a following space or end of string).
pub fn command_starts_with_exe(command: &str, exe: &str) -> bool {
    let command = command.trim();
    let slash_alt = if exe.contains('\\') {
        exe.replace('\\', "/")
    } else {
        exe.replace('/', "\\")
    };
    for raw in [exe, slash_alt.as_str()] {
        if command == raw || command.starts_with(&format!("{raw} ")) {
            return true;
        }
        let quoted = format!("\"{raw}\"");
        if command == quoted || command.starts_with(&format!("{quoted} ")) {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn native_short_path(path: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buf = vec![0u16; 32768];
    let len =
        unsafe { kernel32::GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || (len as usize) >= buf.len() {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

#[cfg(windows)]
mod kernel32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetShortPathNameW(
            lpsz_long_path: *const u16,
            lpsz_short_path: *mut u16,
            cch_buffer: u32,
        ) -> u32;
    }
}

#[cfg(not(windows))]
fn native_short_path(_path: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_token_uses_forward_slashes_for_git_bash() {
        // Backslashes are bash escapes: Devin runs hooks through Git Bash, so
        // `C:\Users\...` collapses and fails with exit 127 (issue #55).
        // Forward slashes work in bash, cmd, and PowerShell alike.
        assert_eq!(
            format_windows_shell_exe(r"C:\Users\me\AppData\Local\Programs\toksave\rtk.exe"),
            "C:/Users/me/AppData/Local/Programs/toksave/rtk.exe"
        );
        assert_eq!(
            format_windows_shell_exe(r"C:/Users/me/AppData/Local/Programs/toksave/rtk.exe"),
            "C:/Users/me/AppData/Local/Programs/toksave/rtk.exe"
        );
    }

    #[test]
    fn windows_token_without_spaces_is_unquoted() {
        let t = format_windows_shell_exe(r"C:\Users\me\rtk.exe");
        assert!(!t.contains('"'), "{t}");
        assert!(!t.starts_with('&'), "cmd treats & as a command separator");
        assert!(!t.contains('\''), "cmd treats single quotes as literals");
        assert!(!t.contains('\\'), "backslashes are bash escapes: {t}");
    }

    #[test]
    fn windows_token_with_spaces_is_double_quoted_when_no_short_name() {
        let t = format_windows_shell_exe(r"C:\Users\Jon Marien\rtk.exe");
        assert_eq!(t, r#""C:/Users/Jon Marien/rtk.exe""#);
        assert!(!t.starts_with('&'));
    }

    #[test]
    fn windows_token_with_spaces_known_limitation_powershell51() {
        // Locks the documented limitation: with spaces and no 8.3 short name
        // the token is double-quoted, which cmd and Git Bash run but Windows
        // PowerShell 5.1 does not (it needs `&` before a quoted program
        // path). Only installs under a spaced path on 8.3-disabled machines
        // are affected; the common %LOCALAPPDATA%\Programs\toksave path has
        // no spaces and stays unquoted.
        let t = format_windows_shell_exe(r"C:\Users\Jon Marien\rtk.exe");
        assert_eq!(t, r#""C:/Users/Jon Marien/rtk.exe""#);
    }

    #[test]
    fn prefix_match_accepts_either_slash_style() {
        let exe = r"C:\Users\me\rtk.exe";
        assert!(command_starts_with_exe(
            r"C:\Users\me\rtk.exe git status",
            exe
        ));
        assert!(command_starts_with_exe(
            r"C:/Users/me/rtk.exe git status",
            exe
        ));
        assert!(command_starts_with_exe(r"rtk git status", "rtk"));
        assert!(command_starts_with_exe(r"rtk.exe git status", "rtk.exe"));
        assert!(!command_starts_with_exe("git status", exe));
    }
}
