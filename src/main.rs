//! `routine` — executable markdown on rails.
mod cron;
mod doc;
mod due;
mod health;
mod lock;
mod record;
mod run;
mod setup;
mod state;
mod status;
mod sync_ci;
mod sys;

use std::{
    env,
    io::ErrorKind,
    process::{Command, ExitCode},
};

/// The release's `YYYY.M.N`, stamped through `ROUTINE_VERSION` by the release workflow, else the
/// crate's.
const VERSION: &str = match option_env!("ROUTINE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

const USAGE: &str = "routine — executable markdown on rails

  routine run <name>     run one routine document
  routine run --due      run every due routine (silent when none are)
  routine status         schedule × due? × last run, one row per routine
  routine health         one verdict over the home, silent but for findings; --json one line for an app
  routine ack <name>     hold a failed last run's exit as known, [reason…]; --clear drops it
  routine pause <name>   hold it off the tick, [reason…]; run <name> still runs it
  routine resume <name>  lift the pause; a fire it missed runs on the next tick
  routine claude [args…] become claude, in place; macOS then charges its privacy checks to claude, not to routine
  routine setup          install the release and its upgrade agent (hotswap), load the tick; --remove undoes it (install/uninstall alias)
  routine upgrade        swap to the latest release; --check, --back, --retry
  routine sync-ci        (re)write ./.github/workflows/routines.yaml here
  routine help           this text · --version the release, YYYY.M.N

exit: 64 usage/unknown routine, recorded for a bad doc or no home · 73 mktemp failed or state unwritable ·
      75 lock held · 78 requires missing · 124 timeout · 129/130/143 HUP/INT/TERM ·
      else the failing block's code · run --due 1 when any routine failed · health 1 when anything is red ·
      ack 64 unknown routine or no failed run, 73 ack unwritable ·
      pause, resume 64 unknown routine, 73 marker unwritable ·
      claude 127 not found, 1 when it cannot start or macOS cannot charge it for itself, else claude's own code ·
      setup 1 when the release cannot install, a plist cannot land or bootstrap fails · upgrade 1 red, 2 unable to try

env: ROUTINE_HOME ROUTINE_DIR ROUTINE_STATE ROUTINE_CLAUDE ROUTINE_NOW ROUTINE_PMSET
";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    #[expect(
        clippy::indexing_slicing,
        reason = "each index is inside the length its arm's slice pattern matched"
    )]
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "a slice pattern binds by reference only through ref, which ref_patterns forbids"
    )]
    let code = match &*args.iter().map(String::as_str).collect::<Vec<_>>() {
        [] | ["" | "help" | "-h" | "--help", ..] => {
            print!("{USAGE}");
            0
        }
        ["--version" | "-V", ..] => {
            println!("routine {VERSION}");
            0
        }
        ["claude", ..] => {
            let claude = state::var("ROUTINE_CLAUDE").unwrap_or_else(|| "claude".into());
            let Err(error) = sys::exec(Command::new(&claude).args(env::args_os().skip(2)));
            eprintln!("routine: {}: {error}", claude.display());
            if error.kind() == ErrorKind::NotFound {
                127
            } else {
                1
            }
        }
        ["ack" | "pause" | "resume" | "run"]
        | ["ack" | "pause" | "resume" | "run", ""]
        | ["health", _, ..]
            if args[1..] != ["--json"] =>
        {
            eprint!("{USAGE}");
            64
        }
        [
            verb @ ("ack" | "health" | "pause" | "resume" | "run" | "status"),
            rest @ ..,
        ] => match state::now() {
            Ok(now) if *verb == "ack" => health::ack(rest, now),
            Ok(now) if *verb == "health" => health::health(!rest.is_empty(), now),
            Ok(now) if matches!(*verb, "pause" | "resume") => {
                health::pause(*verb == "pause", rest, now)
            }
            Ok(now) if *verb == "run" && rest[0] == "--due" => due::due(now),
            Ok(now) if *verb == "run" => run::run(rest[0], now),
            Ok(now) => {
                let (dir, states, _) = state::roots();
                status::status(&dir, &states, now);
                0
            }
            Err(value) => {
                eprintln!("routine: ROUTINE_NOW={value} is not an integer");
                64
            }
        },
        ["sync-ci", ..] => {
            sync_ci::sync_ci();
            0
        }
        [verb @ ("install" | "uninstall"), ..]
        | [verb @ "setup"]
        | [verb @ "setup", "--remove"] => {
            setup::setup(*verb == "uninstall" || args.len() > 1 && *verb == "setup").map_or_else(
                |error| {
                    eprintln!("routine: {error}");
                    1
                },
                |()| 0,
            )
        }
        ["setup", ..] => {
            eprint!("{USAGE}");
            64
        }
        ["upgrade", ..] => setup::upgrade(&args[1..]),
        [verb, ..] => {
            eprint!("routine: unknown command {verb}\n{USAGE}");
            64
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
