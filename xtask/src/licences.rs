//! `cargo xtask licences`: the licences of everything in a release build, as one text.
//!
//! The GPL, the menus' font, the Rust standard library and every crate Cargo.lock brings
//! into a build for players. Their licences ask for their text and copyright lines to go
//! where the program goes, so release builds carry it (`ruthenium licences`) and a release
//! has it as a file. A crate without a licence text stops this: someone has to look.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::Value;

/// What players' builds are made for. One text for all of them.
const TARGETS: [&str; 4] = [
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
];
const FEATURES: &str = "ruthenium/sdl-static,ruthenium/self-install";
const NAME: &str = "ruthenium-licences.txt";
const RULE: &str =
    "================================================================================";
/// For the few MIT crates published without the text.
const MIT: &str = "\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.";

/// Every licence text, with what it is the licence of. Many crates share one.
type Texts = BTreeMap<String, BTreeSet<String>>;

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let out = match args {
        [] => root.join("target/licences"),
        [flag, value] if flag == "--out" => PathBuf::from(value),
        _ => {
            eprintln!("usage: cargo xtask licences [--out <folder>]");
            return ExitCode::FAILURE;
        }
    };
    match write(root, &out) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("licences: {e}");
            ExitCode::FAILURE
        }
    }
}

fn write(root: &Path, out: &Path) -> Result<String, String> {
    let mut texts = Texts::new();
    let crates = crates(root, &mut texts)?;
    let std = standard_library(root, &mut texts)?;
    let text = document(
        &read(&root.join("LICENSE"))?,
        &read(&root.join("crates/ruthenium-ui/fonts/OFL-Nunito.txt"))?,
        &std,
        &crates,
        &texts,
    );
    // The executable carries it compressed: a megabyte of text is a tenth of that.
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::best());
    let packed = packed
        .write_all(text.as_bytes())
        .and_then(|()| packed.finish())
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let file = out.join(NAME);
    for (path, bytes) in [
        (&file, text.as_bytes()),
        (&out.join(format!("{NAME}.zz")), &packed),
    ] {
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(format!(
        "{}: {} crates, {} texts, {} KiB ({} KiB in the executable)",
        file.display(),
        crates.len(),
        texts.len(),
        text.len() / 1024,
        packed.len() / 1024
    ))
}

fn document(
    gpl: &str,
    ofl: &str,
    std: &str,
    crates: &BTreeMap<String, String>,
    texts: &Texts,
) -> String {
    let mut t = format!(
        "Ruthenium {version}\n\
         Copyright (c) 2026 The Ruthenium contributors\n\n\
         Ruthenium is free software under the GNU General Public License, version 3 or (at\n\
         your option) any later version. It comes with no warranty. Its source code is at\n\
         https://github.com/6a0/Ruthenium, that of this version under the tag v{version}.\n\n\
         This file holds, in this order: that licence; the licence of the menus' font; the\n\
         notices of the Rust standard library; the list of the libraries Ruthenium is built\n\
         with, each with its licence and where its source code is; and their licences' texts.\n",
        version = env!("CARGO_PKG_VERSION")
    );
    let mut section = |title: &str, body: &str| {
        t.push_str(&format!("\n{RULE}\n{title}\n{RULE}\n\n{}\n", body.trim()));
    };
    section("Ruthenium: GNU General Public License", gpl);
    section("Nunito, the menus' font: SIL Open Font License", ofl);
    section("The Rust standard library", std);
    let list: Vec<String> = crates
        .iter()
        .map(|(n, about)| format!("{n}: {about}"))
        .collect();
    section("Libraries", &list.join("\n"));
    for (text, of) in texts {
        let of: Vec<&str> = of.iter().map(String::as_str).collect();
        section(&format!("The licence text of: {}", of.join(", ")), text);
    }
    t
}

/// The crates in players' builds ("name version") with their licence and source, their
/// texts added to `texts`. Build dependencies count: SDL's own source comes as one.
fn crates(root: &Path, texts: &mut Texts) -> Result<BTreeMap<String, String>, String> {
    let mut used = BTreeSet::new();
    for target in TARGETS {
        let tree = cargo(
            root,
            &[
                "tree",
                "--locked",
                "-p",
                "ruthenium",
                "--features",
                FEATURES,
                "--target",
                target,
                "-e",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ],
        )?;
        // "name v1.2.3 (where, if not crates.io) (*)"
        used.extend(tree.lines().filter_map(|l| {
            let (name, rest) = l.split_once(" v")?;
            Some(format!("{name} {}", rest.split(' ').next()?))
        }));
    }
    let metadata = cargo(root, &["metadata", "--locked", "--format-version", "1"])?;
    let metadata: Value = serde_json::from_str(&metadata).map_err(|e| e.to_string())?;
    let packages = metadata["packages"].as_array().ok_or("no packages")?;
    let mut found = BTreeMap::new();
    for p in packages {
        let text = |key: &str| p[key].as_str().unwrap_or_default();
        let name = format!("{} {}", text("name"), text("version"));
        // This repository's own crates have no source.
        if p["source"].is_null() || !used.contains(&name) {
            continue;
        }
        let folder = Path::new(text("manifest_path"))
            .parent()
            .ok_or_else(|| format!("{name}: no folder"))?;
        let mut files = Vec::new();
        licence_files(folder, &mut files).map_err(|e| format!("{name}: {e}"))?;
        let licence = text("license");
        let mut own = Vec::new();
        for f in files {
            own.push(read(&f)?);
        }
        if own.is_empty() {
            own.push(without_text(&name, licence, &p["authors"])?);
        }
        for t in own {
            texts.entry(tidy(&t)).or_default().insert(name.clone());
        }
        let source = match text("repository") {
            "" => format!("https://crates.io/crates/{}", text("name")),
            url => url.to_owned(),
        };
        let licence = if licence.is_empty() {
            "see its text"
        } else {
            licence
        };
        found.insert(name, format!("{licence}, {source}"));
    }
    if found.is_empty() {
        return Err("cargo tree named no crates".into());
    }
    Ok(found)
}

/// The text for a crate that was published without one: MIT's, where that is offered.
fn without_text(name: &str, licence: &str, authors: &Value) -> Result<String, String> {
    if !licence.split([' ', '/', '(', ')']).any(|l| l == "MIT") {
        return Err(format!("{name} ({licence:?}) has no licence text"));
    }
    let authors: Vec<&str> = authors
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let who = if authors.is_empty() {
        format!("the authors of {name}")
    } else {
        authors.join(", ")
    };
    Ok(format!("MIT License\n\nCopyright (c) {who}\n\n{MIT}"))
}

/// The licence and notice files in a crate, those of code it brings along included.
fn licence_files(folder: &Path, into: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            licence_files(&path, into)?;
        } else if is_licence(&path) {
            into.push(path);
        }
    }
    Ok(())
}

fn is_licence(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_ascii_uppercase();
    let starts = [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "COPYRIGHT",
        "NOTICE",
        "UNLICENSE",
    ];
    // "license.rs" is code, "LICENSE-2.0" a licence.
    let code = [".RS", ".C", ".H", ".PY", ".HTML", ".JSON", ".TOML"];
    starts.iter().any(|s| name.starts_with(s)) && !code.iter().any(|c| name.ends_with(c))
}

/// The notices that come with the compiler, for the library it puts into every program:
/// what they say of its files, with the texts of the crates it is built with in `texts`.
fn standard_library(root: &Path, texts: &mut Texts) -> Result<String, String> {
    let sysroot = output(
        Command::new("rustc")
            .current_dir(root)
            .args(["--print", "sysroot"]),
    )?;
    let docs = Path::new(sysroot.trim()).join("share/doc/rust");
    let own = "the Rust standard library";
    for name in ["Apache-2.0", "MIT", "LLVM-exception", "NCSA", "Unicode-3.0"] {
        let text = read(&docs.join(format!("licenses/{name}.txt")))?;
        texts.entry(tidy(&text)).or_default().insert(own.into());
    }
    let (about, notices) = notices(&read(&docs.join("COPYRIGHT-library.html"))?);
    if notices.is_empty() {
        return Err("COPYRIGHT-library.html has no notices: has its layout changed?".into());
    }
    for (of, text) in notices {
        texts
            .entry(tidy(&text))
            .or_default()
            .insert(format!("{of} (in {own})"));
    }
    Ok(about)
}

/// The page as text without its `<pre>` blocks, and those with the `<h3>` they are under.
fn notices(page: &str) -> (String, Vec<(String, String)>) {
    let page = page.split_once("<body>").map_or(page, |(_, body)| body);
    let (mut about, mut found) = (String::new(), Vec::new());
    let mut heading = String::new();
    for (i, part) in page.split("<pre>").enumerate() {
        let rest = if i == 0 {
            part
        } else {
            let (text, rest) = part.split_once("</pre>").unwrap_or((part, ""));
            found.push((heading.clone(), plain(text)));
            rest
        };
        if let Some((_, h)) = rest.rsplit_once("<h3>") {
            heading = plain(h.split("</h3>").next().unwrap_or_default());
        }
        about.push_str(rest);
    }
    // The page is mostly blank lines once its tags are gone.
    let about = plain(&about);
    let lines: Vec<&str> = about
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    (lines.join("\n"), found)
}

/// HTML without its tags and entities.
fn plain(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    for (entity, c) in [
        ("&#34;", "\""),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&#60;", "<"),
        ("&lt;", "<"),
        ("&#62;", ">"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        text = text.replace(entity, c);
    }
    text.trim().to_owned()
}

/// One form for texts that differ in line ends and blank edges alone.
fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

fn read(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn cargo(root: &Path, args: &[&str]) -> Result<String, String> {
    output(Command::new(env!("CARGO")).current_dir(root).args(args))
}

fn output(command: &mut Command) -> Result<String, String> {
    let done = command.output().map_err(|e| format!("{command:?}: {e}"))?;
    if !done.status.success() {
        let said = String::from_utf8_lossy(&done.stderr);
        return Err(format!("{command:?}: {}", said.trim()));
    }
    String::from_utf8(done.stdout).map_err(|e| format!("{command:?}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mit_crates_may_come_without_a_text() {
        let authors = serde_json::json!(["Ann <ann@example.com>"]);
        for licence in [
            "MIT",
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "(MIT OR Zlib)",
        ] {
            let text = without_text("a 1.0.0", licence, &authors).unwrap();
            assert!(
                text.contains("Copyright (c) Ann <ann@example.com>"),
                "{licence}"
            );
        }
        let text = without_text("a 1.0.0", "MIT", &Value::Null).unwrap();
        assert!(text.contains("Copyright (c) the authors of a 1.0.0"));
        for licence in ["", "Apache-2.0", "MIT-0", "GPL-2.0-only"] {
            assert!(
                without_text("a 1.0.0", licence, &authors).is_err(),
                "{licence}"
            );
        }
    }

    #[test]
    fn licence_files_are_told_from_code() {
        for name in [
            "LICENSE",
            "license-mit",
            "LICENSE-2.0",
            "COPYING.txt",
            "NOTICE",
            "UNLICENSE",
        ] {
            assert!(is_licence(Path::new(name)), "{name}");
        }
        for name in ["license.rs", "README.md", "notice.html"] {
            assert!(!is_licence(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn the_compiler_s_notices_are_read() {
        let page = "<title>no</title><body><p>Some &amp;amp; words</p>\n\n<h3>a-1.0</h3>\
                    <summary>LICENSE</summary><pre>\nA &#34;text&#34;\n</pre>\
                    <pre>Another</pre><h3>b-2.0</h3><pre>&lt;B&gt;</pre></body>";
        let (about, found) = notices(page);
        assert!(about.starts_with("Some &amp; words\n"), "{about}");
        assert!(
            !about.contains("Another") && !about.contains("no"),
            "{about}"
        );
        let of = |of: &str, text: &str| (of.to_owned(), text.to_owned());
        assert_eq!(
            found,
            [
                of("a-1.0", "A \"text\""),
                of("a-1.0", "Another"),
                of("b-2.0", "<B>")
            ]
        );
    }
}
