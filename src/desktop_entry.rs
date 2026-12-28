//! Desktop entry for the root launcher on Linux. An executable there carries no
//! icon and some file managers (GNOME Files) do not start programs on a double
//! click, so the launcher keeps `tty-rs.desktop` next to itself and can register
//! the same entry in the user's application menu.
use std::path::{Path, PathBuf};

pub const FILE: &str = "tty-rs.desktop";

fn text(path: &Path) -> Result<&str, String> {
    let text = path.to_str().ok_or("the install path is not valid UTF-8")?;
    if text.chars().any(char::is_control) {
        return Err("the install path contains control characters".into());
    }
    // The format can express a literal % (as %%), but GLib looks for the program
    // before it reads that, so such an entry never starts. Found by launching one.
    if text.contains('%') {
        return Err("the install path contains '%', which desktop entries cannot start".into());
    }
    Ok(text)
}

/// A value of type string: only the backslash needs escaping.
fn string_value(text: &str) -> String {
    text.replace('\\', "\\\\")
}

/// One quoted argument of the Exec key. Inside the quotes `"`, `` ` ``, `$` and
/// `\` take a backslash, and the result is then escaped once more as a string
/// value. `text` holds no `%`, which would start a field code.
fn exec_argument(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(character);
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    string_value(&quoted)
}

/// The entry for a program installed at `root`.
pub fn entry(root: &Path) -> Result<String, String> {
    let launcher = root.join("tty-rs");
    let launcher = text(&launcher)?;
    let icon = root.join("assets").join("icon.png");
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=tty-rs\n\
         GenericName=Serial Terminal\n\
         GenericName[zh_TW]=串列埠終端\n\
         Comment=Serial, TCP and SSH terminal with live monitoring\n\
         Comment[zh_TW]=串列埠、TCP 與 SSH 終端，含即時監看\n\
         TryExec={}\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=System;TerminalEmulator;\n\
         StartupNotify=true\n",
        string_value(launcher),
        exec_argument(launcher),
        string_value(text(&icon)?),
    ))
}

/// Writes `file` unless it already holds `content`; true when it was written.
fn write(file: &Path, content: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(file).is_ok_and(|current| current == content) {
        return Ok(false);
    }
    std::fs::write(file, content)?;
    // File managers only offer to start entries that are marked executable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(true)
}

/// Keeps `root/tty-rs.desktop` pointing at `root`, wherever the folder was moved.
pub fn refresh(root: &Path) -> std::io::Result<bool> {
    let content = entry(root).map_err(std::io::Error::other)?;
    write(&root.join(FILE), &content)
}

/// The user's application menu folder: `$XDG_DATA_HOME/applications`, or
/// `~/.local/share/applications` when that variable is unset or not absolute.
pub fn applications(data_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    data_home
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".local").join("share")))
        .map(|data| data.join("applications"))
}

/// Registers the entry in `applications`; returns the file that was written.
pub fn install(root: &Path, applications: &Path) -> std::io::Result<PathBuf> {
    let content = entry(root).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(applications)?;
    let file = applications.join(FILE);
    write(&file, &content)?;
    Ok(file)
}

/// Removes the entry from `applications`; false when there was none.
pub fn remove(applications: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(applications.join(FILE)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_paths() {
        assert_eq!(
            exec_argument("/opt/tty-rs/tty-rs"),
            "\"/opt/tty-rs/tty-rs\""
        );
        assert_eq!(exec_argument("/my apps/tty-rs"), "\"/my apps/tty-rs\"");
        // $ and ` take a backslash, which is doubled again as a string value.
        assert_eq!(exec_argument("/a$b`c"), "\"/a\\\\$b\\\\`c\"");
        assert_eq!(exec_argument("/a\"b"), "\"/a\\\\\"b\"");
        assert_eq!(exec_argument("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(string_value("/a\\b $x"), "/a\\\\b $x");
        assert!(entry(Path::new("/bad\nname")).is_err());
        assert!(entry(Path::new("/50%/tty-rs")).unwrap_err().contains('%'));
    }
    #[test]
    fn desktop_entry_lists_the_launcher_and_icon() {
        let root = Path::new("/opt/tty rs");
        let content = entry(root).unwrap();
        let launcher = root.join("tty-rs");
        let icon = root.join("assets").join("icon.png");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines[0], "[Desktop Entry]");
        for expected in [
            "Type=Application".to_owned(),
            "Name=tty-rs".to_owned(),
            "Terminal=false".to_owned(),
            format!("TryExec={}", string_value(launcher.to_str().unwrap())),
            format!("Exec={}", exec_argument(launcher.to_str().unwrap())),
            format!("Icon={}", string_value(icon.to_str().unwrap())),
        ] {
            assert!(lines.contains(&expected.as_str()), "missing {expected}");
        }
        // Every line is a group header or key=value, and no key repeats.
        let mut keys: Vec<&str> = lines[1..]
            .iter()
            .map(|line| line.split_once('=').expect("key=value").0)
            .collect();
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }
    #[test]
    fn desktop_entry_refresh_install_and_remove() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tmp/desktop-entry-{}", std::process::id()));
        let (first, second) = (root.join("first"), root.join("second home"));
        let menu = root.join("share").join("applications");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        assert!(refresh(&first).unwrap(), "written the first time");
        assert!(!refresh(&first).unwrap(), "left alone when already right");
        // The folder was moved: the entry in it is corrected on the next start.
        std::fs::copy(first.join(FILE), second.join(FILE)).unwrap();
        assert!(refresh(&second).unwrap());
        assert_eq!(
            std::fs::read_to_string(second.join(FILE)).unwrap(),
            entry(&second).unwrap()
        );

        let file = install(&second, &menu).unwrap();
        assert_eq!(file, menu.join(FILE));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            entry(&second).unwrap()
        );
        assert!(remove(&menu).unwrap());
        assert!(!remove(&menu).unwrap(), "nothing left to remove");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn desktop_entry_application_folder() {
        let home = || Some(PathBuf::from("/home/user"));
        let fallback = Path::new("/home/user")
            .join(".local")
            .join("share")
            .join("applications");
        assert_eq!(applications(None, home()), Some(fallback.clone()));
        // A relative XDG_DATA_HOME is invalid and ignored.
        assert_eq!(
            applications(Some("relative".into()), home()),
            Some(fallback)
        );
        assert_eq!(applications(None, None), None);
    }
}
