//! `ruthenium uninstall` (PLAN Stage 6), what Windows's list of installed apps and the
//! Linux menu entry's Uninstall run. It asks in the system's own dialog, so it works even
//! when the game can't start, then removes the shortcuts, the uninstall entry and the
//! program, and the data folder too if the player says so. Windows won't remove a running
//! program, so its folder goes a moment after this one stops.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ruthenium_platform::ask;
use ruthenium_prepare::discover::Env;

use super::shortcuts::{self, Places};

const TITLE: &str = "Uninstall Ruthenium";
const USAGE: &str = "usage: ruthenium uninstall [--yes [--delete-data]]";

/// What uninstalling removes.
#[derive(Debug, Clone)]
struct Installed {
    program: PathBuf,
    places: Places,
    /// The data folder: settings, accounts, screenshots, game files.
    data: Option<PathBuf>,
    /// The cache folder: servers' resource packs, skins (on Windows inside the data folder).
    cache: Option<PathBuf>,
}

/// What uninstalling did.
#[derive(Debug, Default)]
struct Removed {
    failed: Vec<String>,
    /// Windows: the program's folder, to go once this program has stopped.
    after_exit: Option<PathBuf>,
}

pub fn run(args: &[String]) -> ExitCode {
    let (mut yes, mut delete_data) = (false, false);
    for a in args {
        match a.as_str() {
            "--yes" => yes = true,
            "--delete-data" => delete_data = true,
            _ => {
                eprintln!("ruthenium uninstall: unknown option {a}\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    let say = |message: &str| {
        if yes || ask(TITLE, message, &["OK"], 0, 0).is_err() {
            println!("{message}");
        }
    };
    if cfg!(target_os = "macos") {
        say("To uninstall Ruthenium, move it from the Applications folder to the Bin.");
        return ExitCode::SUCCESS;
    }
    let env = Env::from_process();
    let Some(program) = super::place(&env) else {
        say("Ruthenium can't tell where it would be installed: there is no home folder.");
        return ExitCode::FAILURE;
    };
    let what = Installed {
        places: Places::new(&env, &program),
        program,
        data: ruthenium_prepare::default_data_dir(&env),
        cache: ruthenium_prepare::default_cache_dir(&env),
    };
    if !what.there() {
        say("Ruthenium isn't installed for this user.");
        return ExitCode::SUCCESS;
    }
    let delete_data = if yes {
        delete_data
    } else {
        match ask(
            TITLE,
            "Remove Ruthenium from this computer?",
            &["Uninstall", "Cancel"],
            0,
            1,
        ) {
            Ok(Some(0)) => {}
            Ok(_) => return ExitCode::SUCCESS,
            Err(e) => {
                eprintln!(
                    "ruthenium uninstall: no dialog to ask with ({e}). Run \
                     `ruthenium uninstall --yes` to uninstall without asking, with \
                     --delete-data to delete your settings, accounts and game files too."
                );
                return ExitCode::FAILURE;
            }
        }
        what.data.as_deref().is_some_and(Path::is_dir)
            && ask(
                TITLE,
                "Delete your settings, accounts, screenshots and game files too?\n\n\
                 Kept, they are there again if you install Ruthenium later.",
                &["Keep Them", "Delete Them"],
                0,
                0,
            ) == Ok(Some(1))
    };
    let removed = what.remove(delete_data);
    for f in &removed.failed {
        eprintln!("ruthenium uninstall: {f}");
    }
    let mut message = if removed.failed.is_empty() {
        String::from("Ruthenium is uninstalled.")
    } else {
        format!(
            "Ruthenium is uninstalled, but some of it couldn't be removed:\n\n{}",
            removed.failed.join("\n")
        )
    };
    if let Some(data) = what.data.as_deref().filter(|d| !delete_data && d.is_dir()) {
        message.push_str(&format!(
            "\n\nYour settings and game files are still in {}.",
            data.display()
        ));
    }
    say(&message);
    if let Some(dir) = removed.after_exit
        && let Err(e) = ruthenium_platform::remove_after_exit(&dir)
    {
        eprintln!("ruthenium uninstall: {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    if removed.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

impl Installed {
    /// Whether there is anything to uninstall.
    fn there(&self) -> bool {
        let p = self.places.present();
        self.program.exists()
            || p.menu
            || p.desktop
            || (self.places.uninstall_entry
                && ruthenium_platform::uninstall_entry_text(shortcuts::ENTRY, "DisplayName")
                    .is_ok())
    }

    fn remove(&self, delete_data: bool) -> Removed {
        let mut removed = Removed {
            failed: shortcuts::remove(&self.places),
            after_exit: None,
        };
        let note = |failed: &mut Vec<String>, what: &Path, r: std::io::Result<()>| match r {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                failed.push(format!("{}: {e}", what.display()));
            }
            _ => {}
        };
        let folder = self.program.parent().unwrap_or(&self.program);
        if cfg!(windows) {
            // The folder is Ruthenium's own (`Programs\\Ruthenium`).
            let running_there = std::env::current_exe()
                .and_then(|e| e.canonicalize())
                .ok()
                .zip(folder.canonicalize().ok())
                .is_some_and(|(exe, dir)| exe.starts_with(dir));
            if running_there {
                removed.after_exit = Some(folder.to_owned());
            } else {
                note(&mut removed.failed, folder, std::fs::remove_dir_all(folder));
            }
        } else {
            note(
                &mut removed.failed,
                &self.program,
                std::fs::remove_file(&self.program),
            );
            let leftovers = folder.join(super::LEFTOVERS);
            note(
                &mut removed.failed,
                &leftovers,
                std::fs::remove_file(&leftovers),
            );
            ruthenium_update::clean(folder);
            // (Only if empty.)
            let _ = std::fs::remove_dir(folder);
        }
        if delete_data && let Some(data) = &self.data {
            // Signed out first: the sign-ins are in the system's credential store.
            let mut accounts = ruthenium_auth::AccountStore::open(data);
            let ids: Vec<String> = accounts.accounts().iter().map(|a| a.id.clone()).collect();
            for id in ids {
                if let Err(e) = accounts.remove(&id) {
                    removed.failed.push(format!("signing out: {e}"));
                }
            }
            note(&mut removed.failed, data, std::fs::remove_dir_all(data));
        }
        if delete_data && let Some(cache) = &self.cache {
            note(&mut removed.failed, cache, std::fs::remove_dir_all(cache));
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux's layout: the program inside the data folder.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn uninstalling_removes_the_program_and_shortcuts_and_the_data_only_if_asked() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("share/ruthenium");
        let cache = dir.path().join("cache/ruthenium");
        std::fs::create_dir_all(cache.join("server-packs")).unwrap();
        let what = Installed {
            program: data.join("bin/ruthenium"),
            places: Places {
                menu: Some(
                    dir.path()
                        .join("share/applications/dev.ruthenium.Ruthenium.desktop"),
                ),
                desktop: None,
                icons: Some(dir.path().join("share/icons/hicolor")),
                uninstall_entry: false,
            },
            data: Some(data.clone()),
            cache: Some(cache.clone()),
        };
        let install = |what: &Installed| {
            std::fs::create_dir_all(data.join("bin")).unwrap();
            std::fs::write(&what.program, "a program").unwrap();
            std::fs::write(data.join("bin").join(super::super::LEFTOVERS), "").unwrap();
            // A new version waiting, and half of one.
            for name in [
                "ruthenium.new",
                "ruthenium.new.list",
                "ruthenium.new.partial",
            ] {
                std::fs::write(data.join("bin").join(name), "").unwrap();
            }
            std::fs::write(data.join("options.toml"), "settings").unwrap();
            let menu = shortcuts::Wanted {
                menu: true,
                desktop: false,
            };
            assert!(shortcuts::add(&what.places, &what.program, menu).is_empty());
        };
        assert!(!what.there());
        install(&what);
        assert!(what.there());

        let removed = what.remove(false);
        assert!(removed.failed.is_empty(), "{:?}", removed.failed);
        assert_eq!(removed.after_exit, None);
        assert!(!what.there());
        assert!(!data.join("bin").exists());
        assert!(data.join("options.toml").is_file() && cache.is_dir());

        install(&what);
        assert!(what.remove(true).failed.is_empty());
        assert!(!data.exists() && !cache.exists());
        assert!(!what.there());
    }

    #[test]
    fn unknown_options_are_refused() {
        assert_eq!(run(&["--everything".into()]), ExitCode::FAILURE);
    }
}
