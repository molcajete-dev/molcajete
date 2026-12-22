//! Names that end up in paths and command lines.

/// Accepts service names that are safe as a directory and account name.
pub fn parse_service_name(name: &str) -> Result<String, String> {
    let valid = !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        Ok(name.to_owned())
    } else {
        Err("use up to 80 letters, digits, '-' and '_'".to_owned())
    }
}

/// The program that a Scoop shim starts, from the text of its `.shim` file.
/// The shim itself cannot be copied elsewhere.
pub fn shim_target(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let value = value.trim().trim_matches('"');
        (key.trim() == "path" && !value.is_empty()).then_some(value)
    })
}

/// Whether a service's command line starts `executable`.
pub fn runs_executable(command_line: &str, executable: &str) -> bool {
    let command_line = command_line.trim_start().to_lowercase();
    let executable = executable.to_lowercase();
    let rest = match command_line.strip_prefix('"') {
        Some(quoted) => quoted
            .strip_prefix(&executable)
            .and_then(|rest| rest.strip_prefix('"')),
        None => command_line.strip_prefix(&executable),
    };
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Turns `\\?\C:\dir`, as `canonicalize` returns it, into `C:\dir`.
pub fn without_verbatim_prefix(path: &str) -> &str {
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_names_cannot_leave_their_directory() {
        assert!(parse_service_name("molcajeted-test_2").is_ok());
        for name in ["", "..", "a\\b", "a/b", "a b", "a\"b", "a:b"] {
            assert!(parse_service_name(name).is_err(), "{name:?}");
        }
        assert!(parse_service_name(&"a".repeat(81)).is_err());
    }

    #[test]
    fn reads_the_target_of_a_scoop_shim() {
        let text = "path = \"C:\\Users\\me\\scoop\\apps\\ffmpeg\\current\\bin\\ffmpeg.exe\"\r\nargs = -x\r\n";
        assert_eq!(
            shim_target(text),
            Some("C:\\Users\\me\\scoop\\apps\\ffmpeg\\current\\bin\\ffmpeg.exe")
        );
        assert_eq!(shim_target("path = C:\\a.exe"), Some("C:\\a.exe"));
        assert_eq!(shim_target("args = -x"), None);
    }

    #[test]
    fn shortens_only_verbatim_drive_paths() {
        assert_eq!(
            without_verbatim_prefix(r"\\?\C:\bin\a.exe"),
            r"C:\bin\a.exe"
        );
        assert_eq!(
            without_verbatim_prefix(r"\\?\UNC\host\a"),
            r"\\?\UNC\host\a"
        );
        assert_eq!(without_verbatim_prefix(r"C:\a.exe"), r"C:\a.exe");
    }

    #[test]
    fn recognizes_its_own_command_line() {
        let exe = "C:\\Program Files\\molcajete\\molcajeted\\molcajeted.exe";
        assert!(runs_executable(&format!("\"{exe}\" service run"), exe));
        assert!(runs_executable(&exe.to_uppercase(), exe));
        assert!(!runs_executable("C:\\nssm\\nssm.exe", exe));
        assert!(!runs_executable(&format!("{exe}.old"), exe));
    }
}
