//! `ruthenium locate` and `ruthenium prepare`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use ruthenium_prepare::discover::{self, Candidate, Env, Launcher};
use ruthenium_prepare::job::{self, Error, Event, Monitor, Request};
use ruthenium_prepare::{datagen, exporters, supported_version};

#[derive(Debug, Default)]
struct Options {
    from: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    java: Option<PathBuf>,
    exporters: Option<PathBuf>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .map(PathBuf::from)
                .ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--from" => opts.from = Some(value()?),
            "--data-dir" => opts.data_dir = Some(value()?),
            "--java" => opts.java = Some(value()?),
            "--exporters" => opts.exporters = Some(value()?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(opts)
}

fn candidates(opts: &Options, env: &Env) -> Vec<Candidate> {
    let version = supported_version();
    match &opts.from {
        Some(folder) => discover::search_folder(folder, version),
        None => discover::search(&discover::default_roots(env), version),
    }
}

fn print_candidates(candidates: &[Candidate]) {
    for c in candidates {
        match &c.outcome {
            Ok(install) => println!(
                "  ok        {:<18} {} (client jar: {})",
                c.launcher.name(),
                c.root.display(),
                install
                    .client_jar
                    .strip_prefix(&c.root)
                    .unwrap_or(&install.client_jar)
                    .display()
            ),
            Err(why) => println!(
                "  {:<9} {:<18} {} ({why})",
                "-",
                c.launcher.name(),
                c.root.display()
            ),
        }
    }
}

fn not_found(opts: &Options, candidates: &[Candidate]) -> ExitCode {
    let id = supported_version().id;
    let names: Vec<&str> = Launcher::ALL.iter().map(|l| l.name()).collect();
    eprintln!(
        "No verified Minecraft {id} install found.\nPlay {id} once in your launcher ({}), then run this again.",
        names.join(", ")
    );
    if candidates.is_empty() {
        if let Some(from) = &opts.from {
            eprintln!("{} does not look like a launcher folder.", from.display());
        }
    } else {
        eprintln!("Searched:");
        print_candidates(candidates);
    }
    eprintln!("If your launcher keeps its files elsewhere, pass --from <folder>.");
    ExitCode::FAILURE
}

pub fn locate(args: &[String]) -> ExitCode {
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => return usage_error(&e),
    };
    let found = candidates(&opts, &Env::from_process());
    if discover::first_install(&found).is_none() {
        return not_found(&opts, &found);
    }
    println!("Minecraft {}:", supported_version().id);
    print_candidates(&found);
    ExitCode::SUCCESS
}

pub fn prepare(args: &[String]) -> ExitCode {
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => return usage_error(&e),
    };
    let env = Env::from_process();
    let version = supported_version();
    let Some(data_dir) = opts
        .data_dir
        .clone()
        .or_else(|| ruthenium_prepare::default_data_dir(&env))
    else {
        eprintln!("cannot work out a data folder; pass --data-dir <folder>");
        return ExitCode::FAILURE;
    };
    let request = Request {
        version,
        cache: data_dir.join("game"),
        env,
        from: opts.from.clone(),
        java: opts.java.clone(),
        exporters: opts.exporters.clone(),
        // (Downloads only follow a sign-in, which the client's setup does.)
        download: None,
    };
    let mut since = Instant::now();
    let result = job::run(&request, &Monitor::default(), &mut |event| {
        let took = since.elapsed();
        since = Instant::now();
        match event {
            Event::Using(install) => println!(
                "Using {} at {}",
                install.launcher.name(),
                install.root.display()
            ),
            Event::Imported(imported, None) => {
                println!("Import: up to date ({})", imported.dir.display());
            }
            Event::Imported(_, Some(s)) => println!(
                "Import: {} asset objects; {} files linked, {} copied, {} already present ({took:.1?})",
                s.objects, s.linked, s.copied, s.present
            ),
            Event::Downloaded(_, s) => println!(
                "Download: {} files ({} MB), {} already present ({took:.1?})",
                s.downloaded,
                s.bytes / 1_000_000,
                s.present
            ),
            Event::Runtime(dir) => {
                println!("Java runtime: downloaded to {} ({took:.1?})", dir.display())
            }
            Event::Java(java) => println!("Java: {} ({})", java.description, java.path.display()),
            Event::Reports(true) => println!("Data generator: done ({took:.1?})"),
            Event::Reports(false) => println!("Data generator: up to date"),
            Event::Exports(bundle, true) => println!("Exporters: done ({bundle}, {took:.1?})"),
            Event::Exports(_, false) => println!("Exporters: up to date"),
        }
    });
    match result {
        Ok(imported) => {
            println!("Reports: {}", datagen::reports_dir(&imported).display());
            println!("Exports: {}", exporters::exports_dir(&imported).display());
            ExitCode::SUCCESS
        }
        Err(Error::NotFound(found)) => not_found(&opts, &found),
        // A development build without the bundle still gets the import and the reports.
        Err(Error::NoExporters) => {
            println!(
                "Exporters: no {} found; build it with `cargo xtask exporters` or pass --exporters <jar>. Skipped.",
                exporters::BUNDLE_NAME
            );
            ExitCode::SUCCESS
        }
        Err(e @ Error::NoJava(_)) => {
            eprintln!(
                "{e}\nInstall a Java {}+ runtime or pass --java <path>.",
                version.java.major
            );
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("{msg}\n\n{}", crate::USAGE);
    ExitCode::FAILURE
}
