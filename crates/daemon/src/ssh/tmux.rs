//! Opening the SSH session in a tmux session (`tmux-session`), so that
//! what runs in the terminal can split it into panes and is still there
//! when the connection is opened again.

/// Longest session name accepted.
const MAX_NAME: usize = 64;

/// What tmux is told about the terminal (`-T`, tmux 3.2 and later). sshd
/// accepts neither `COLORTERM` nor most other variables, and from
/// `xterm-256color` alone tmux assumes 256 colours and no clipboard.
const FEATURES: &str = "RGB,clipboard,sync,title";

/// Whether `name` can be a session name: tmux rejects `.` and `:`, and
/// the name becomes part of a shell command.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The command that attaches to the tmux session `name`, creating it
/// first when it does not exist, or `None` for a name that is not
/// [`valid_name`].
///
/// sshd runs it with the user's shell, which starts itself again as a
/// login shell: tmux is then found where an interactive login finds it
/// (Homebrew's directory on macOS, for one). The script inside is limited
/// to what POSIX shells and fish read alike. Without tmux it says so and
/// leaves the user in a login shell; a tmux older than 3.2 is started
/// without the terminal features.
pub fn command(name: &str) -> Option<String> {
    valid_name(name).then(|| {
        format!(
            "exec \"$SHELL\" -lc '\
             command -v tmux >/dev/null 2>&1 && tmux -T RGB -V >/dev/null 2>&1 \
             && exec tmux -T {FEATURES} new-session -A -s {name}; \
             command -v tmux >/dev/null 2>&1 && exec tmux new-session -A -s {name}; \
             echo \"molcajete: tmux was not found on this host; starting a shell instead\"; \
             exec \"$SHELL\" -l'"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_names() {
        for name in ["main", "claude-1", "team_A", "0", &"a".repeat(64)] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "",
            "a b",
            "a.b",
            "a:b",
            "a'b",
            "a;reboot",
            "$(id)",
            "a\nb",
            "세션",
            &"a".repeat(65),
        ] {
            assert!(!valid_name(name), "{name}");
            assert_eq!(command(name), None, "{name}");
        }
    }

    #[test]
    fn command_attaches_or_creates() {
        let command = command("team-1").unwrap();
        assert!(command.starts_with("exec \"$SHELL\" -lc '"));
        assert!(
            command.contains("exec tmux -T RGB,clipboard,sync,title new-session -A -s team-1; ")
        );
        // A tmux without -T, then no tmux at all.
        assert!(command.contains("&& exec tmux new-session -A -s team-1; echo "));
        assert!(command.ends_with("exec \"$SHELL\" -l'"));
    }

    /// The script is one single-quoted word of the outer command.
    #[test]
    fn script_is_one_quoted_word() {
        let command = command("main").unwrap();
        assert_eq!(command.matches('\'').count(), 2);
        assert!(command.ends_with('\''));
    }
}
