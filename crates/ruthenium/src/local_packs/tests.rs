use super::*;

fn compat(c: char) -> Compatibility {
    match c {
        'o' => Compatibility::TooOld,
        'n' => Compatibility::TooNew,
        'u' => Compatibility::Unknown,
        _ => Compatibility::Compatible,
    }
}

fn config(kind: char) -> Config {
    let (required, position, fixed) = match kind {
        'V' => (true, Position::Bottom, false),
        'S' => (true, Position::Top, true),
        'R' => (true, Position::Top, false),
        'B' => (false, Position::Bottom, false),
        'F' => (false, Position::Top, true),
        'X' => (true, Position::Bottom, true),
        _ => (false, Position::Top, false),
    };
    Config {
        required,
        position,
        fixed,
    }
}

/// Packs as the golden file writes them: `id:kind:compat`, spaces between.
fn packs(specs: &str) -> Vec<PackInfo> {
    specs
        .split(' ')
        .map(|s| {
            let mut p = s.split(':');
            let id = p.next().unwrap().to_owned();
            let kind = p.next().unwrap().chars().next().unwrap();
            let c = p.next().unwrap().chars().next().unwrap();
            PackInfo {
                title: Value::String(id.clone()),
                id,
                description: Value::String(String::new()),
                source: match kind {
                    'S' => Source::Server,
                    'V' => Source::Vanilla,
                    _ => Source::Folder,
                },
                compatibility: compat(c),
                config: config(kind),
                path: None,
            }
        })
        .collect()
}

fn list(s: &str) -> Vec<String> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split(',').map(str::to_owned).collect()
    }
}

/// The state as the golden file writes it: both lists, the repository's selection, and
/// what each pack (Selected's, then Available's) can do.
fn describe(m: &Model) -> String {
    let ids = |l: &[PackInfo]| {
        l.iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut out = format!(
        "S={}|U={}|R={}|",
        ids(m.selected()),
        ids(m.unselected()),
        m.repository().selected().join(",")
    );
    let flags: Vec<String> = m
        .selected()
        .iter()
        .chain(m.unselected())
        .map(|p| {
            let id = p.id.as_str();
            let f = |on: bool, c: char| if on { c } else { '-' };
            [
                f(m.can_select(id), 'S'),
                f(m.can_unselect(id), 'U'),
                f(m.can_move_up(id), '^'),
                f(m.can_move_down(id), 'v'),
            ]
            .iter()
            .collect()
        })
        .collect();
    out.push_str(&flags.join(" "));
    out
}

/// Every step of vanilla's own model, replayed: the lists, the repository's selection and
/// what each pack can do, after each.
#[test]
fn the_selection_changes_as_vanillas() {
    let mut wrong = Vec::new();
    for (case, (specs, steps)) in golden::MODELS.iter().enumerate() {
        let mut repo = Repository::new(packs(specs));
        let (start, expected) = steps[0];
        repo.set_selected(&list(start.trim_start_matches("start ").trim()));
        let mut m = Model::new(repo);
        if describe(&m) != expected {
            wrong.push(format!(
                "case {case} start\n  vanilla {expected}\n  ours    {}",
                describe(&m)
            ));
            continue;
        }
        for (step, expected) in &steps[1..] {
            let (op, arg) = step.split_once(' ').unwrap_or((step, ""));
            match op {
                "select" => m.select(arg),
                "unselect" => m.unselect(arg),
                "up" => m.move_up(arg),
                "down" => m.move_down(arg),
                "find" => m.find_new_packs(packs(arg)),
                "commit" => {
                    m.commit();
                }
                _ => panic!("unknown step {step}"),
            }
            if describe(&m) != *expected {
                wrong.push(format!(
                    "case {case} {step}\n  vanilla {expected}\n  ours    {}",
                    describe(&m)
                ));
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        golden::MODELS.len(),
        wrong.join("\n")
    );
}

/// The saved selection read back as vanilla's `Options` reads it.
#[test]
fn the_saved_selection_loads_as_vanillas() {
    let mut wrong = Vec::new();
    for (specs, saved, incompatible, selected, kept, kept_incompatible) in golden::LOADS {
        let mut repo = Repository::new(packs(specs));
        let mut s = Selection {
            packs: list(saved),
            incompatible: list(incompatible),
        };
        s.load_into(&mut repo);
        let got = (
            repo.selected().join(","),
            s.packs.join(","),
            s.incompatible.join(","),
        );
        let want = (
            selected.to_string(),
            kept.to_string(),
            kept_incompatible.to_string(),
        );
        if got != want {
            wrong.push(format!(
                "{specs} / {saved} / {incompatible}\n  vanilla {want:?}\n  ours    {got:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The selection saved: the fixed packs never, the incompatible ones marked; a change
/// asks for a reload, the same list doesn't.
#[test]
fn the_selection_is_saved_as_vanilla_saves_it() {
    let mut repo = Repository::new(packs(
        "vanilla:V:c file/a:O:c file/old:O:o server/00000000/x:S:c",
    ));
    repo.set_selected(&list("file/old,vanilla,file/a"));
    assert_eq!(
        repo.selected(),
        list("file/old,vanilla,file/a,server/00000000/x")
    );
    let mut s = Selection::default();
    assert!(s.update_from(&repo));
    assert_eq!(s.packs, list("file/old,vanilla,file/a"));
    assert_eq!(s.incompatible, list("file/old"));
    assert!(!s.update_from(&repo), "the same list: no reload");
    let text = s.toml_section();
    let table: toml::Table = text.parse().unwrap();
    assert_eq!(
        Selection::parse(table.get("resource_packs").and_then(toml::Value::as_table)),
        s
    );
    // The stack: lowest first, the server's left to the server.
    let stack = stack_of(&repo);
    let ids: Vec<&str> = stack.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["file/old", "vanilla", "file/a"]);
    assert!(!is_vanilla(&stack) && is_vanilla(&vanilla_stack()));
    assert!(same_stack(
        &vanilla_stack(),
        &stack_of(&Repository::new(packs("vanilla:V:c")))
    ));
    assert_eq!(stack[1].path, None);
    assert_eq!(PackInfo::vanilla().title_text(), "Default");
}

/// Ids sort as Java's strings do: by UTF-16 units, so a character past U+FFFF comes
/// before U+FF21.
#[test]
fn ids_sort_as_javas_strings() {
    assert_eq!(
        java_order("file/\u{1F600}", "file/\u{FF21}"),
        Ordering::Less
    );
    assert_eq!("file/\u{1F600}".cmp("file/\u{FF21}"), Ordering::Greater);
    assert_eq!(java_order("B", "a"), Ordering::Less);
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

const META: &str = r#"{"pack": {"description": "mine", "min_format": 97, "max_format": 98}}"#;

/// The folder's packs, as `FolderRepositorySource` lists them: folders with a
/// `pack.mcmeta` and `.zip` files vanilla can read, by `file/<name>`; links, other
/// files and packs vanilla wouldn't list are left out; the folder is made if it isn't
/// there.
#[test]
fn the_folder_lists_what_vanilla_lists() {
    let t = tmp();
    let folder = t.path().join("resourcepacks");
    assert!(folder_packs(&folder).is_empty());
    assert!(folder.is_dir());
    write(&folder.join("Folder Pack/pack.mcmeta"), META.as_bytes());
    write(
        &folder.join("old/pack.mcmeta"),
        br#"{"pack": {"description": "old", "pack_format": 34}}"#,
    );
    write(
        &folder.join("none/pack.mcmeta"),
        br#"{"pack": {"pack_format": 97}}"#,
    );
    write(&folder.join("nometa/assets/x"), b"");
    write(&folder.join("notes.txt"), b"");
    let zip = crate::test_zip::zip(&[("pack.mcmeta", META.as_bytes())]);
    write(&folder.join("z.zip"), &zip);
    write(&folder.join("z.ZIP"), &zip);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(folder.join("Folder Pack"), folder.join("linked")).unwrap();
        write(&folder.join("has link/pack.mcmeta"), META.as_bytes());
        std::os::unix::fs::symlink(folder.join("notes.txt"), folder.join("has link/x")).unwrap();
        assert_eq!(detect(&folder.join("has link")), Detected::Link);
    }
    let mut found: Vec<(String, Compatibility)> = folder_packs(&folder)
        .into_iter()
        .map(|p| (p.id, p.compatibility))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found,
        [
            ("file/Folder Pack".into(), Compatibility::Compatible),
            ("file/old".into(), Compatibility::TooOld),
            ("file/z.zip".into(), Compatibility::Compatible),
        ]
    );
    assert_eq!(detect(&folder.join("notes.txt")), Detected::NotPack);
    assert_eq!(detect(&folder.join("z.zip")), Detected::Pack { dir: false });
}

/// Dropped packs are copied in whole; a file already there isn't overwritten (and the
/// copy reports the failure).
#[test]
fn dropped_packs_are_copied_in() {
    let t = tmp();
    let (from, folder) = (t.path().join("from"), t.path().join("resourcepacks"));
    write(&from.join("p/pack.mcmeta"), META.as_bytes());
    write(&from.join("p/assets/minecraft/a.txt"), b"a");
    write(&from.join("q.zip"), b"zip");
    std::fs::create_dir_all(&folder).unwrap();
    let packs = [from.join("p"), from.join("q.zip")];
    assert_eq!(names(&packs), "p, q.zip");
    assert!(copy_packs(&packs, &folder));
    assert_eq!(
        std::fs::read(folder.join("p/assets/minecraft/a.txt")).unwrap(),
        b"a"
    );
    assert_eq!(std::fs::read(folder.join("q.zip")).unwrap(), b"zip");
    write(&from.join("q.zip"), b"new");
    assert!(!copy_packs(&[from.join("q.zip")], &folder));
    assert_eq!(std::fs::read(folder.join("q.zip")).unwrap(), b"zip");
}

/// The watch sees a pack come, a file inside one change, and nothing when nothing does.
#[test]
fn the_watch_sees_changes_in_the_folder_and_its_folders() {
    let t = tmp();
    let folder = t.path();
    write(&folder.join("p/pack.mcmeta"), META.as_bytes());
    let w = Watch::look(folder);
    assert_eq!(w, Watch::look(folder));
    write(&folder.join("q.zip"), b"zip");
    let w2 = Watch::look(folder);
    assert_ne!(w, w2);
    write(&folder.join("p/pack.png"), b"png");
    assert_ne!(w2, Watch::look(folder));
}

/// An icon is scaled to 64 x 64, its colour premultiplied; a picture too large or not a
/// picture is none.
#[test]
fn icons_are_scaled_and_bounded() {
    let img = Image {
        width: 2,
        height: 1,
        pixels: vec![0xFFFF_0000, 0x8000_00FF],
    };
    let rgba = scaled_icon(&img);
    assert_eq!(rgba.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
    assert_eq!(&rgba[..4], &[255, 0, 0, 255]);
    let right = ((ICON_SIZE - 1) * 4) as usize;
    assert_eq!(&rgba[right..right + 4], &[0, 0, 128, 128]);
    // A 128-wide picture: each texel the mean of 2 x 2.
    let img = Image {
        width: 128,
        height: 128,
        pixels: (0..128 * 128)
            .map(|i| {
                if (i % 128) % 2 == 0 {
                    0xFFFF_FFFF
                } else {
                    0xFF00_0000
                }
            })
            .collect(),
    };
    assert_eq!(&scaled_icon(&img)[..4], &[128, 128, 128, 255]);
    let t = tmp();
    let dir = t.path().join("p");
    write(&dir.join("pack.mcmeta"), META.as_bytes());
    write(&dir.join("pack.png"), b"not a picture");
    let mut info = PackInfo::vanilla();
    info.path = Some(dir);
    assert!(icon(&info).is_none());
}

/// A server's pack is listed as vanilla lists it, and its description is decorated.
#[test]
fn a_servers_pack_is_world_specific() {
    let p = server_pack(
        1,
        0x0123_4567_89ab_cdef_0011_2233_4455_6677,
        Value::from("d"),
        Compatibility::Compatible,
    );
    assert_eq!(p.id, "server/00000001/01234567-89ab-cdef-0011-223344556677");
    assert_eq!(p.title_text(), "World Specific Resources");
    assert_eq!(p.config, Config::SERVER);
    let d = p.extended_description();
    assert_eq!(d["translate"], "pack.nameAndSource");
    assert_eq!(d["with"][1]["translate"], "pack.source.server");
}

/// The game's built-in packs, where the game is imported: listed as vanilla lists them.
#[test]
fn the_built_in_packs_are_vanillas() {
    let Some(game) = std::env::var_os("RUTHENIUM_GAME_DIR").map(PathBuf::from) else {
        eprintln!("RUTHENIUM_GAME_DIR is not set; skipped");
        return;
    };
    let packs = built_in_packs(&game);
    if packs.is_empty() {
        eprintln!("no imported game in {}; skipped", game.display());
        return;
    }
    let mut seen: Vec<(String, String, Compatibility)> = packs
        .iter()
        .map(|p| (p.id.clone(), p.title_text(), p.compatibility))
        .collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        [
            (
                "high_contrast".into(),
                "High Contrast".into(),
                Compatibility::Compatible
            ),
            (
                "programmer_art".into(),
                "Programmer Art".into(),
                Compatibility::Compatible
            ),
        ]
    );
    assert!(
        packs
            .iter()
            .all(|p| p.source == Source::BuiltIn && p.config == Config::OPTIONAL)
    );
    // Each opens as a local pack does.
    for p in &packs {
        let path = p.path.as_ref().unwrap();
        ruthenium_assets::Pack::open_local(path, &Limits::local(), Default::default()).unwrap();
        assert!(icon(p).is_some(), "{} has an icon", p.id);
    }
}
