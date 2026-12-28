#[cfg(any(not(windows), test))]
use std::borrow::Cow;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(windows))]
use std::process::Stdio;
#[cfg(any(not(windows), test))]
use std::sync::OnceLock;
use std::thread;

/// Locate the directory that holds steamcmd/, downloads/, config/ and sounds/.
pub fn project_dir() -> PathBuf {
    let configured = env::var_os("WORKSHOPDL_PROJECT_DIR").map(PathBuf::from);
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let project = find_project_dir(configured, cwd, env::current_exe().ok());
    if is_writable(&project) {
        return project;
    }
    user_data_dir()
        .filter(|dir| is_writable(dir))
        .unwrap_or(project)
}

#[cfg(not(windows))]
fn find_project_dir(configured: Option<PathBuf>, cwd: PathBuf, exe: Option<PathBuf>) -> PathBuf {
    if let Some(path) = configured.filter(|path| is_project_dir(path)) {
        return path;
    }

    if is_project_dir(&cwd) {
        return cwd;
    }
    let nested = cwd.join("Project");
    if is_project_dir(&nested) {
        return nested;
    }

    if let Some(exe) = exe {
        for ancestor in exe.ancestors().skip(1).take(5) {
            if is_project_dir(ancestor) {
                return ancestor.to_path_buf();
            }
            let nested = ancestor.join("Project");
            if is_project_dir(&nested) {
                return nested;
            }
        }
    }

    cwd
}

/// The working directory is ignored: started from a shortcut it can be
/// System32, which has a config folder of its own.
#[cfg(windows)]
fn find_project_dir(configured: Option<PathBuf>, cwd: PathBuf, exe: Option<PathBuf>) -> PathBuf {
    if let Some(path) = configured.filter(|path| is_project_dir(path)) {
        return path;
    }
    let Some(dir) = exe.as_deref().and_then(Path::parent) else {
        return cwd.join("Project");
    };
    if is_project_dir(dir) {
        return dir.to_path_buf();
    }
    dir.ancestors()
        .take(5)
        .map(|ancestor| ancestor.join("Project"))
        .find(|nested| is_project_dir(nested))
        .unwrap_or_else(|| dir.join("Project"))
}

/// Used when the program sits in a folder the user cannot write to.
fn user_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    return crate::windows::local_data_dir();
    #[cfg(not(windows))]
    return Some(crate::desktop::data_home().join(crate::desktop::APP_ID));
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".workshopdl-{}", std::process::id()));
    let written = fs::create_dir_all(dir).is_ok() && fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    written
}

/// SteamCMD lives in the data folder, unless Windows forces another place.
pub fn steamcmd_dir(project: &Path) -> PathBuf {
    let dir = project.join("steamcmd");
    #[cfg(windows)]
    if !dir.to_string_lossy().is_ascii() {
        return crate::windows::ascii_steamcmd_dir().unwrap_or(dir);
    }
    dir
}

/// Keep a console program from opening a window of its own.
pub fn hide_console(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        crate::windows::CREATE_NO_WINDOW,
    );
    command
}

fn is_project_dir(path: &Path) -> bool {
    path.join("run.sh").is_file()
        || path.join("sounds").is_dir()
        || path.join("steamcmd").is_dir()
        || path.join("config").is_dir()
}

pub fn default_output_dir(project: &Path) -> PathBuf {
    project.join("downloads")
}

/// Expand a leading `~` or `~/...` against the home folder.
pub fn expand_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let home = env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if trimmed == "~" {
        if let Ok(home) = home {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\").filter(|_| cfg!(windows)))
    {
        if let Ok(home) = home {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

#[cfg(any(not(windows), test))]
pub fn strip_ansi(text: &str) -> Cow<'_, str> {
    if !text.as_bytes().contains(&0x1b) {
        return Cow::Borrowed(text);
    }
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap());
    re.replace_all(text, "")
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Very small HTML entity decoder covering the entities Steam uses.
pub fn html_unescape(text: &str) -> String {
    if !text.as_bytes().contains(&b'&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < text.len() {
        if bytes[i] != b'&' {
            let ch = text[i..].chars().next().unwrap_or('\u{fffd}');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let Some(end) = text[i..].find(';').map(|n| i + n) else {
            out.push('&');
            i += 1;
            continue;
        };
        if end - i > 32 {
            out.push('&');
            i += 1;
            continue;
        }
        let entity = &text[i + 1..end];
        let decoded = if let Some(hex) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "times" => Some('×'),
                "middot" => Some('·'),
                "bull" => Some('•'),
                "deg" => Some('°'),
                "plusmn" => Some('±'),
                "frac12" => Some('½'),
                "frac14" => Some('¼'),
                "frac34" => Some('¾'),
                "euro" => Some('€'),
                "pound" => Some('£'),
                "yen" => Some('¥'),
                "cent" => Some('¢'),
                "sect" => Some('§'),
                "para" => Some('¶'),
                "dagger" => Some('†'),
                "Dagger" => Some('‡'),
                "permil" => Some('‰'),
                "prime" => Some('′'),
                "Prime" => Some('″'),
                "larr" => Some('←'),
                "rarr" => Some('→'),
                "uarr" => Some('↑'),
                "darr" => Some('↓'),
                "harr" => Some('↔'),
                "hearts" => Some('♥'),
                "spades" => Some('♠'),
                "clubs" => Some('♣'),
                "diams" => Some('♦'),
                "star" => Some('☆'),
                "starf" => Some('★'),
                "check" => Some('✓'),
                "cross" => Some('✗'),
                "phone" => Some('☎'),
                "female" => Some('♀'),
                "male" => Some('♂'),
                _ => None,
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
            i = end + 1;
        } else {
            out.push('&');
            i += 1;
        }
    }
    out
}

#[cfg(not(windows))]
pub fn spawn_detached(mut command: Command) {
    let _ = thread::Builder::new()
        .name("detached-cmd".to_string())
        .spawn(move || {
            if let Ok(mut child) = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let _ = child.wait();
            }
        });
}

#[cfg(windows)]
pub fn open_path(path: &Path) {
    // The trailing separator opens the folder even when a program has the same name.
    let folder = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    crate::windows::shell_open(folder.join("").as_os_str());
}

#[cfg(windows)]
pub fn open_url(url: &str) {
    if url.starts_with("https://") {
        crate::windows::shell_open(url.as_ref());
    }
}

#[cfg(not(windows))]
pub fn open_path(path: &Path) {
    let mut command = Command::new("xdg-open");
    command.arg(path);
    spawn_detached(command);
}

#[cfg(not(windows))]
pub fn open_url(url: &str) {
    let mut command = Command::new("xdg-open");
    command.arg(url);
    spawn_detached(command);
}

/// Play sounds/finish.*, or a beep when there is no file or no player.
pub fn play_finish_sound(project: &Path) {
    let mut folders = vec![project.join("sounds")];
    if let Some(dir) = env::current_exe().ok().as_deref().and_then(Path::parent) {
        folders.push(dir.join("Project").join("sounds"));
    }
    let _ = thread::Builder::new()
        .name("finish-sound".to_string())
        .spawn(move || {
            let candidates = [
                "finish.mp3",
                "finish.ogg",
                "finish.flac",
                "finish.wav",
                "finish.m4a",
            ];
            let Some(path) = folders
                .iter()
                .flat_map(|folder| candidates.iter().map(|name| folder.join(name)))
                .find(|path| path.is_file())
            else {
                play_beep();
                return;
            };

            if !play_file(&path) {
                play_beep();
            }
        });
}

#[cfg(windows)]
use crate::windows::{beep as play_beep, play_sound as play_file};

#[cfg(not(windows))]
fn play_file(path: &Path) -> bool {
    let attempts: &[(&str, &[&str])] = &[
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
        ("mpv", &["--really-quiet", "--no-video"]),
        ("paplay", &[]),
        ("pw-play", &[]),
        ("aplay", &["-q"]),
    ];
    for (program, args) in attempts {
        if let Ok(mut child) = Command::new(program)
            .args(*args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = child.wait();
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
fn play_beep() {
    let _ = fs::write("/dev/tty", b"\x07");
}

pub fn recursive_copy(source: &Path, dest: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let target = dest.join(entry.file_name());
            if file_type.is_dir() {
                recursive_copy(&entry.path(), &target)?;
            } else if file_type.is_symlink() {
                let link = fs::read_link(entry.path())?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(link, &target)?;
                #[cfg(windows)]
                if entry.path().is_dir() {
                    std::os::windows::fs::symlink_dir(link, &target)?;
                } else {
                    std::os::windows::fs::symlink_file(link, &target)?;
                }
            } else {
                fs::copy(entry.path(), &target)?;
            }
        }
    } else {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, dest)?;
    }
    Ok(())
}

pub fn move_path(source: &Path, dest: &Path) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    match rename(source, dest) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            recursive_copy(source, dest)?;
            if source.is_dir() {
                fs::remove_dir_all(source)?;
            } else {
                fs::remove_file(source)?;
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(not(windows))]
use std::fs::rename;

/// SteamCMD or a virus scanner can keep fresh files open for a moment, and
/// Windows refuses to move a folder with open files.
#[cfg(windows)]
fn rename(source: &Path, dest: &Path) -> std::io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    let mut attempts = 0;
    loop {
        match fs::rename(source, dest) {
            Err(error)
                if attempts < 20
                    && matches!(
                        error.raw_os_error(),
                        Some(ACCESS_DENIED | SHARING_VIOLATION)
                    ) =>
            {
                attempts += 1;
                thread::sleep(std::time::Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

/// Unpack a zip, refusing any entry that would land outside `target`.
pub fn extract_zip(path: &Path, target: &Path) -> Result<(), String> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let target = target
        .canonicalize()
        .map_err(|error| format!("Could not resolve extraction folder: {error}"))?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
        if entry.is_symlink() {
            continue;
        }
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("Unsafe path in archive: {:?}", entry.name()));
        };
        #[cfg(windows)]
        let relative: PathBuf = relative
            .components()
            .map(|part| match part {
                std::path::Component::Normal(name) => {
                    windows_file_name(&name.to_string_lossy()).into()
                }
                part => part.as_os_str().to_os_string(),
            })
            .collect();
        let destination = target.join(relative);
        if !destination.starts_with(&target) {
            return Err(format!("Unsafe path in archive: {:?}", entry.name()));
        }
        if entry.is_dir() {
            fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut output = fs::File::create(&destination).map_err(|error| error.to_string())?;
        std::io::copy(&mut entry, &mut output).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&destination, fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

/// Mods packed on Linux can hold names that Windows does not allow.
#[cfg(any(windows, test))]
fn windows_file_name(name: &str) -> String {
    let mut name: String = name
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/' => '_',
            ch if ch.is_control() => '_',
            ch => ch,
        })
        .collect();
    let kept = name.trim_end_matches(['.', ' ']).len();
    if kept < name.len() {
        name.truncate(kept);
        name.push('_');
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |prefix: &str| {
        stem.get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            && matches!(stem.as_bytes()[3..], [b'1'..=b'9'])
    };
    let reserved = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device));
    if reserved || numbered("COM") || numbered("LPT") {
        name.insert(0, '_');
    }
    name
}

/// Move the complete characters of `raw` to `out` and keep a cut-off one.
pub fn decode_utf8_prefix(raw: &mut Vec<u8>, out: &mut String) {
    loop {
        match std::str::from_utf8(raw) {
            Ok(valid) => {
                out.push_str(valid);
                raw.clear();
                break;
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if valid_up_to > 0 {
                    out.push_str(std::str::from_utf8(&raw[..valid_up_to]).unwrap_or_default());
                }
                if let Some(invalid_len) = error.error_len() {
                    out.push('\u{fffd}');
                    raw.drain(..valid_up_to + invalid_len);
                } else {
                    raw.drain(..valid_up_to);
                    break;
                }
            }
        }
    }
}

pub fn dir_has_files(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("workshopdl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn release_archive_uses_the_project_folder_beside_the_program() {
        let root = scratch("archive");
        let elsewhere = root.join("elsewhere");
        let app = root.join("WorkshopDL");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(app.join("Project/sounds")).unwrap();
        let exe = Some(app.join("workshopdl"));
        assert_eq!(
            find_project_dir(None, elsewhere.clone(), exe.clone()),
            app.join("Project")
        );

        // Releases before 2.1.0 kept their data right beside the program.
        fs::create_dir_all(app.join("config")).unwrap();
        assert_eq!(find_project_dir(None, elsewhere, exe), app);
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_working_directory_with_a_config_folder_is_ignored() {
        let root = scratch("cwd");
        let system = root.join("System32");
        fs::create_dir_all(system.join("config")).unwrap();
        let exe = Some(root.join("app").join("workshopdl.exe"));
        assert_eq!(
            find_project_dir(None, system, exe),
            root.join("app").join("Project")
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_windows_rejects_are_replaced() {
        for (name, expected) in [
            ("model.mdl", "model.mdl"),
            ("a:b?.txt", "a_b_.txt"),
            ("notes. ", "notes_"),
            ("con.txt", "_con.txt"),
            ("Com1", "_Com1"),
            ("com10.txt", "com10.txt"),
            ("icon.png", "icon.png"),
            ("\u{4e0b}\u{8f7d}", "\u{4e0b}\u{8f7d}"),
        ] {
            assert_eq!(windows_file_name(name), expected);
        }
    }

    #[test]
    fn extract_zip_stays_inside_the_target() {
        use std::io::Write;
        let root = scratch("zip");
        let options = zip::write::SimpleFileOptions::default();
        for (index, name) in [
            "good/file.txt",
            "../evil.txt",
            "good/../../evil.txt",
            "/evil.txt",
        ]
        .into_iter()
        .enumerate()
        {
            let archive = root.join(format!("{index}.zip"));
            let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            writer.start_file(name, options).unwrap();
            writer.write_all(b"data").unwrap();
            writer.finish().unwrap();
            let target = root.join("out");
            fs::create_dir_all(&target).unwrap();
            let result = extract_zip(&archive, &target);
            assert_eq!(result.is_ok(), index == 0, "{name}: {result:?}");
            assert!(!root.join("evil.txt").exists());
        }
        assert!(root.join("out/good/file.txt").is_file());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn strip_ansi_fast_path_and_escape_stripping() {
        let plain = strip_ansi("Downloading item 12345");
        assert!(matches!(plain, Cow::Borrowed(_)));
        assert_eq!(plain, "Downloading item 12345");

        let colored = strip_ansi("\x1b[32mSuccess!\x1b[0m");
        assert_eq!(colored, "Success!");
    }

    #[test]
    fn expand_path_handles_tilde() {
        let home = env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
        if !home.is_empty() {
            assert_eq!(expand_path("~"), PathBuf::from(&home));
            assert_eq!(
                expand_path("~/Downloads"),
                PathBuf::from(&home).join("Downloads")
            );
        }
        assert_eq!(expand_path("/tmp/workshop"), PathBuf::from("/tmp/workshop"));
    }
}
