//! The installed program's shortcuts (PLAN Stage 6): the app menu's entry and one on the
//! desktop, each a switch on the install screen, with the logo as their icon.
//!
//! - Linux: desktop entries, the menu's named after the app id
//!   (`~/.local/share/applications/dev.ruthenium.Ruthenium.desktop`) so the window gets
//!   its icon from it, and the logo in the hicolor icon theme. Right-clicked, the entry
//!   offers Uninstall.
//! - Windows: `.lnk` files, an icon file beside the program, and always the entry in the
//!   list of installed apps (that is how the program is uninstalled there).
//! - macOS: none; the Applications folder is the menu.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ruthenium_platform::{EntryValue, Link};
use ruthenium_prepare::discover::Env;

use super::VERSION;

/// The Windows uninstall entry's key.
pub const ENTRY: &str = "Ruthenium";
const COMMENT: &str = "A PvP-focused client for Minecraft: Java Edition";
const PUBLISHER: &str = "6a0";
const HOMEPAGE: &str = "https://github.com/6a0/Ruthenium";
/// The icon theme's sizes, and the Windows icon file's.
const ICON_SIZES: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
const ICO_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

fn app_id() -> &'static str {
    ruthenium_platform::APP_ID
        .to_str()
        .expect("the app id is ASCII")
}

/// Where this user's shortcuts go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// The app menu's entry (a desktop entry, or a `.lnk` in the Start menu's programs).
    pub menu: Option<PathBuf>,
    /// The one on the desktop.
    pub desktop: Option<PathBuf>,
    /// Linux: the hicolor icon theme's folder. Windows: the icon file beside the program.
    pub icons: Option<PathBuf>,
    /// Windows: the entry in the list of installed apps (one per user, so tests leave it
    /// out).
    pub uninstall_entry: bool,
}

/// Which shortcuts to make, or which there are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wanted {
    pub menu: bool,
    pub desktop: bool,
}

impl Places {
    /// The places for the program installed at `program`.
    pub fn new(env: &Env, program: &Path) -> Places {
        if cfg!(target_os = "macos") {
            return Places::default();
        }
        // (A desktop folder that is the home folder isn't one.)
        let desktop = ruthenium_platform::desktop_folder()
            .filter(|d| env.home.as_deref() != Some(d.as_path()));
        if cfg!(windows) {
            return Places {
                menu: env.appdata.as_ref().map(|a| {
                    a.join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs")
                        .join("Ruthenium.lnk")
                }),
                desktop: desktop.map(|d| d.join("Ruthenium.lnk")),
                icons: program.parent().map(|p| p.join("ruthenium.ico")),
                uninstall_entry: true,
            };
        }
        let share = env
            .xdg_data_home
            .clone()
            .or_else(|| Some(env.home.as_ref()?.join(".local/share")));
        Places {
            menu: share
                .as_ref()
                .map(|s| s.join("applications").join(format!("{}.desktop", app_id()))),
            desktop: desktop.map(|d| d.join("Ruthenium.desktop")),
            icons: share.map(|s| s.join("icons/hicolor")),
            uninstall_entry: false,
        }
    }

    /// The shortcuts there are now. A file of the same name that Ruthenium didn't make
    /// doesn't count.
    pub fn present(&self) -> Wanted {
        Wanted {
            menu: self.menu.as_deref().is_some_and(ours),
            desktop: self.desktop.as_deref().is_some_and(ours),
        }
    }
}

/// Whether the shortcut at `path` is one Ruthenium made.
fn ours(path: &Path) -> bool {
    if cfg!(windows) {
        return ruthenium_platform::link_target(path).is_ok_and(|t| {
            t.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ruthenium.exe"))
        });
    }
    let class = format!("StartupWMClass={}", app_id());
    std::fs::read_to_string(path).is_ok_and(|text| text.lines().any(|l| l == class))
}

fn note(failed: &mut Vec<String>, what: &str, result: io::Result<()>) {
    if let Err(e) = result {
        failed.push(format!("{what}: {e}"));
    }
}

/// Makes the shortcuts `wanted` to the installed `program`, with their icons, and on
/// Windows its uninstall entry. What failed, for the log: the game runs without them.
pub fn add(places: &Places, program: &Path, wanted: Wanted) -> Vec<String> {
    let mut failed = Vec::new();
    if cfg!(target_os = "macos") {
        return failed;
    }
    if cfg!(windows) {
        // Without a place for the icon file, the program stands for its own icon.
        let icon = places.icons.clone().unwrap_or_else(|| program.to_owned());
        if places.icons.is_some() {
            let pngs = ruthenium_ui::logo::icon_pngs(&ICO_SIZES);
            let images: Vec<(u32, Vec<u8>)> = ICO_SIZES.into_iter().zip(pngs).collect();
            note(&mut failed, "icon", std::fs::write(&icon, ico(&images)));
        }
        if places.uninstall_entry {
            note(&mut failed, "uninstall entry", register(program, &icon));
        }
        let folder = program.parent().unwrap_or(program);
        let link = Link {
            target: program,
            description: "Ruthenium",
            icon: &icon,
            working_dir: folder,
        };
        for (want, at, what) in [
            (wanted.menu, &places.menu, "Start menu"),
            (wanted.desktop, &places.desktop, "desktop"),
        ] {
            if let (true, Some(at)) = (want, at) {
                note(&mut failed, what, ruthenium_platform::write_link(at, &link));
            }
        }
        return failed;
    }
    if !wanted.menu && !wanted.desktop {
        return failed;
    }
    let Some(entry) = desktop_entry(program) else {
        failed.push(format!(
            "{}: can't be named in a desktop entry",
            program.display()
        ));
        return failed;
    };
    if let Some(dir) = &places.icons {
        note(&mut failed, "icons", write_icons(dir));
    }
    if let (true, Some(at)) = (wanted.menu, &places.menu) {
        note(&mut failed, "app menu", write_entry(at, &entry, false));
    }
    if let (true, Some(at)) = (wanted.desktop, &places.desktop) {
        // The desktop folder isn't made: a system without one shows no desktop icons.
        let r = if at.parent().is_some_and(Path::is_dir) {
            write_entry(at, &entry, true)
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, "no desktop folder"))
        };
        note(&mut failed, "desktop", r);
    }
    failed
}

/// Removes Ruthenium's shortcuts, icons and (Windows) uninstall entry. What failed.
pub fn remove(places: &Places) -> Vec<String> {
    let mut failed = Vec::new();
    let gone = |path: &Path| match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    for (at, what) in [(&places.menu, "app menu"), (&places.desktop, "desktop")] {
        if let Some(at) = at.as_deref().filter(|p| ours(p)) {
            note(&mut failed, what, gone(at));
        }
    }
    if places.uninstall_entry {
        note(
            &mut failed,
            "uninstall entry",
            ruthenium_platform::remove_uninstall_entry(ENTRY),
        );
    }
    if let (false, Some(dir)) = (cfg!(windows), &places.icons) {
        for side in ICON_SIZES {
            note(&mut failed, "icons", gone(&icon_path(dir, side)));
        }
    }
    failed
}

/// Windows: the uninstall entry, its values as an installer's.
fn register(program: &Path, icon: &Path) -> io::Result<()> {
    let folder = program.parent().unwrap_or(program).display().to_string();
    let uninstall = format!("\"{}\" uninstall", program.display());
    let icon = icon.display().to_string();
    let size_kib = std::fs::metadata(program).map_or(0, |m| m.len() / 1024);
    ruthenium_platform::set_uninstall_entry(
        ENTRY,
        &[
            ("DisplayName", EntryValue::Text("Ruthenium")),
            ("DisplayVersion", EntryValue::Text(VERSION)),
            ("Publisher", EntryValue::Text(PUBLISHER)),
            ("DisplayIcon", EntryValue::Text(&icon)),
            ("InstallLocation", EntryValue::Text(&folder)),
            ("UninstallString", EntryValue::Text(&uninstall)),
            ("URLInfoAbout", EntryValue::Text(HOMEPAGE)),
            ("NoModify", EntryValue::Number(1)),
            ("NoRepair", EntryValue::Number(1)),
            (
                "EstimatedSize",
                EntryValue::Number(u32::try_from(size_kib).unwrap_or(u32::MAX)),
            ),
        ],
    )
}

fn icon_path(theme: &Path, side: u32) -> PathBuf {
    theme
        .join(format!("{side}x{side}"))
        .join("apps")
        .join(format!("{}.png", app_id()))
}

/// The logo at each of the theme's sizes.
fn write_icons(theme: &Path) -> io::Result<()> {
    for (side, png) in ICON_SIZES
        .into_iter()
        .zip(ruthenium_ui::logo::icon_pngs(&ICON_SIZES))
    {
        let path = icon_path(theme, side);
        std::fs::create_dir_all(path.parent().unwrap_or(theme))?;
        std::fs::write(path, png)?;
    }
    // A cache that is there would hide the new icons until it is made again.
    if theme.join("icon-theme.cache").is_file() {
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-q", "-t", "-f"])
            .arg(theme)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

/// Writes a desktop entry whole. On the desktop it is also a launcher: runnable, and
/// marked trusted for GNOME's desktop icons (where `gio` is).
fn write_entry(at: &Path, text: &str, launcher: bool) -> io::Result<()> {
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = at.with_extension("desktop.partial");
    std::fs::write(&partial, text)?;
    #[cfg(unix)]
    if launcher {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&partial, at)?;
    if launcher {
        let _ = Command::new("gio")
            .args(["set", "-t", "string"])
            .arg(at)
            .args(["metadata::trusted", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

/// The desktop entry for `program`; none if its path can't be written in one (not
/// UTF-8, or a line break in it).
fn desktop_entry(program: &Path) -> Option<String> {
    let path = program.to_str().filter(|p| !p.contains(['\n', '\r']))?;
    let exec = exec_argument(path);
    let id = app_id();
    Some(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name=Ruthenium\n\
         Comment={COMMENT}\n\
         Icon={id}\n\
         TryExec={try_exec}\n\
         Exec={exec}\n\
         Terminal=false\n\
         Categories=Game;\n\
         Keywords=Minecraft;PvP;\n\
         StartupNotify=true\n\
         StartupWMClass={id}\n\
         Actions=uninstall;\n\
         \n\
         [Desktop Action uninstall]\n\
         Name=Uninstall Ruthenium\n\
         Exec={exec} uninstall\n",
        try_exec = path.replace('\\', "\\\\"),
    ))
}

/// One `Exec` argument, quoted (spaces stay one argument). The quoting escapes `"`, the
/// backtick, `$` and `\`; the value's own escaping then doubles every `\`, and `%` is
/// doubled so it is no field code.
fn exec_argument(arg: &str) -> String {
    let mut quoted = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '\x60' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\").replace('%', "%%")
}

/// A Windows icon file of PNG images (`(side, png)`), as Vista and later read them.
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = u16::try_from(images.len()).expect("a few sizes");
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (side, png) in images {
        // A side of 256 is written as 0.
        let side = u8::try_from(*side).unwrap_or(0);
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_arguments_are_quoted_and_escaped_twice() {
        assert_eq!(
            exec_argument("/home/a b/.local/bin/ruthenium"),
            "\"/home/a b/.local/bin/ruthenium\""
        );
        assert_eq!(exec_argument("/x/$y\x60z"), "\"/x/\\\\$y\\\\\x60z\"");
        assert_eq!(exec_argument("/x\"y"), "\"/x\\\\\"y\"");
        assert_eq!(exec_argument("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(exec_argument("/100%/r"), "\"/100%%/r\"");
    }

    #[test]
    fn the_desktop_entry_names_the_program_the_icon_and_the_window() {
        let entry =
            desktop_entry(Path::new("/home/p/.local/share/ruthenium/bin/ruthenium")).unwrap();
        for line in [
            "Exec=\"/home/p/.local/share/ruthenium/bin/ruthenium\"",
            "TryExec=/home/p/.local/share/ruthenium/bin/ruthenium",
            "Icon=dev.ruthenium.Ruthenium",
            "StartupWMClass=dev.ruthenium.Ruthenium",
            "Exec=\"/home/p/.local/share/ruthenium/bin/ruthenium\" uninstall",
        ] {
            assert!(entry.lines().any(|l| l == line), "{line}\n{entry}");
        }
        assert!(desktop_entry(Path::new("/a\nb")).is_none());
    }

    #[test]
    fn an_icon_file_lists_its_pngs() {
        let file = ico(&[(16, vec![1, 2, 3]), (256, vec![4, 5])]);
        assert_eq!(&file[..6], &[0, 0, 1, 0, 2, 0]);
        // 16x16: 3 bytes at 38; 256 (as 0): 2 bytes at 41.
        assert_eq!(
            &file[6..22],
            &[16, 16, 0, 0, 1, 0, 32, 0, 3, 0, 0, 0, 38, 0, 0, 0]
        );
        assert_eq!(
            &file[22..38],
            &[0, 0, 0, 0, 1, 0, 32, 0, 2, 0, 0, 0, 41, 0, 0, 0]
        );
        assert_eq!(&file[38..], &[1, 2, 3, 4, 5]);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn shortcuts_are_made_and_removed_and_others_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("share/ruthenium/bin/ruthenium");
        std::fs::create_dir(dir.path().join("Desktop")).unwrap();
        let places = Places {
            menu: Some(
                dir.path()
                    .join("share/applications/dev.ruthenium.Ruthenium.desktop"),
            ),
            desktop: Some(dir.path().join("Desktop/Ruthenium.desktop")),
            icons: Some(dir.path().join("share/icons/hicolor")),
            uninstall_entry: false,
        };
        assert!(add(&places, &program, Wanted::default()).is_empty());
        assert_eq!(places.present(), Wanted::default());
        assert!(!dir.path().join("share").exists());

        let both = Wanted {
            menu: true,
            desktop: true,
        };
        assert_eq!(add(&places, &program, both), Vec::<String>::new());
        assert_eq!(places.present(), both);
        let icon = dir
            .path()
            .join("share/icons/hicolor/256x256/apps/dev.ruthenium.Ruthenium.png");
        assert!(icon.is_file());
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Option<PathBuf>| {
            std::fs::metadata(p.as_ref().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o111
        };
        assert_eq!(mode(&places.desktop), 0o111);
        assert_eq!(mode(&places.menu), 0);

        assert_eq!(remove(&places), Vec::<String>::new());
        assert_eq!(places.present(), Wanted::default());
        assert!(!icon.exists());

        // Someone else's file of the same name stays.
        let other = places.desktop.as_ref().unwrap();
        std::fs::write(other, "[Desktop Entry]\nName=Other\n").unwrap();
        assert!(!places.present().desktop);
        assert!(remove(&places).is_empty());
        assert!(other.exists());

        // No desktop folder: none is made.
        std::fs::remove_file(other).unwrap();
        std::fs::remove_dir(dir.path().join("Desktop")).unwrap();
        let failed = add(&places, &program, both);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(!dir.path().join("Desktop").exists());
    }
}
