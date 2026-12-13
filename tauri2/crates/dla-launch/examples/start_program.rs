//! Start program corrections: the program Play starts for a work where the
//! launcher's own pick is wrong, published in one file the launcher is
//! built with and fetches.
//!
//! ```text
//! start_program add <work> <program> --game <installed folder> [--file <starts.json>]
//! start_program check [<starts.json>]
//! ```
//!
//! `add` finds `<program>` in the game installed at `<installed folder>` as
//! the launcher finds it (at the top, or below the one folder that wraps
//! the game) and writes the work's correction, with the program's SHA-256,
//! into `shared/start-programs/starts.json` or the file `--file` names. The
//! same program again adds the hash of another version of the game; another
//! program replaces the work's correction. Each change raises the work's
//! revision: of the correction the launcher was built with and a fetched
//! one, it uses the higher revision. The file keeps one line a work, in the
//! order of the work codes. Delete a hash by hand to drop a version, or the
//! whole `sha256` list to take any version that has the program.
//!
//! `check` reads the file as the launcher reads the one it is built with
//! and lists each work's correction. It ends with status 1 when the
//! launcher would refuse the file.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

use dla_application::start_corrections::{publish, read_exact};
use dla_domain::{installation::RelativePath, start_correction::StartCorrection};
use dla_launch::installed_program;
use sha2::{Digest, Sha256};

const USAGE: &str = "start_program add <work> <program> --game <installed folder> [--file <starts.json>]\nstart_program check [<starts.json>]";

fn run(arguments: &[String]) -> Result<bool, String> {
    let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    let starts =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/start-programs/starts.json");
    match arguments.as_slice() {
        ["add", work, program, "--game", game] => add(work, program, Path::new(game), &starts),
        ["add", work, program, "--game", game, "--file", file] => {
            add(work, program, Path::new(game), Path::new(file))
        }
        ["check"] => check(&starts),
        ["check", file] => check(Path::new(file)),
        _ => Err(USAGE.to_owned()),
    }
}

fn add(work: &str, program: &str, game: &Path, file: &Path) -> Result<bool, String> {
    let named = |problem: &dyn std::fmt::Display| format!("{}: {problem}", file.display());
    let text = fs::read_to_string(file).map_err(|error| named(&error))?;
    let mut starts = read_exact(&text).map_err(|problem| named(&problem))?;
    let wanted = StartCorrection {
        work: work.to_owned(),
        revision: 1,
        program: RelativePath::parse(program).map_err(|error| format!("{program}: {error}"))?,
        sha256: Vec::new(),
    };
    wanted.validate().map_err(|problem| problem.to_string())?;
    let found =
        installed_program(game, &wanted).map_err(|miss| format!("{}: {miss}", game.display()))?;
    let sha256 = sha256_of(&game.join(found.as_str()))?;
    println!(
        "{} is {found} in {}, SHA-256 {sha256}",
        wanted.program,
        game.display()
    );

    match starts.iter_mut().find(|start| start.work == work) {
        Some(start)
            if start
                .program
                .as_str()
                .eq_ignore_ascii_case(wanted.program.as_str()) =>
        {
            if start.fits_version(&sha256) {
                println!("{work} already starts this program in this version.");
                return Ok(true);
            }
            start.sha256.push(sha256);
            start.revision += 1;
        }
        Some(start) => {
            start.program = wanted.program;
            start.sha256 = vec![sha256];
            start.revision += 1;
        }
        None => starts.push(StartCorrection {
            sha256: vec![sha256],
            ..wanted
        }),
    }
    let published = publish(&starts).map_err(|problem| named(&problem))?;
    fs::write(file, &published).map_err(|error| named(&error))?;
    let start = starts
        .iter()
        .find(|start| start.work == work)
        .expect("the work's correction was just written");
    println!(
        "{}: {work} revision {}: {} ({})",
        file.display(),
        start.revision,
        start.program,
        versions(start)
    );
    Ok(true)
}

fn check(file: &Path) -> Result<bool, String> {
    let text = fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let starts = match read_exact(&text) {
        Ok(starts) => starts,
        Err(problem) => {
            println!("PROBLEM {}: {problem}", file.display());
            return Ok(false);
        }
    };
    for start in &starts {
        println!(
            "{} revision {}: {} ({})",
            start.work,
            start.revision,
            start.program,
            versions(start)
        );
    }
    println!(
        "{}: {} start programs, read as the launcher reads them.",
        file.display(),
        starts.len()
    );
    Ok(true)
}

fn versions(start: &StartCorrection) -> String {
    match start.sha256.len() {
        0 => "any version".to_owned(),
        1 => "1 version".to_owned(),
        count => format!("{count} versions"),
    }
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let failed = |error: io::Error| format!("{}: {error}", path.display());
    let mut file = File::open(path).map_err(failed)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let count = file.read(&mut buffer).map_err(failed)?;
        if count == 0 {
            return Ok(hex::encode(digest.finalize()));
        }
        digest.update(&buffer[..count]);
    }
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
