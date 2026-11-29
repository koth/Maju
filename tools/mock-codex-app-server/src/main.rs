use mock_codex_app_server::scenario::Scenario;
use mock_codex_app_server::server::run_with_logger;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().any(|argument| argument == "--version" || argument == "-V") {
        println!("codex-cli 0.146.0");
        return ExitCode::SUCCESS;
    }
    let scenario_path = match parse_args() {
        Ok(Some(path)) => path,
        Ok(None) => {
            print_usage();
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("mock-codex-app-server: {error}");
            print_usage();
            return ExitCode::from(2);
        }
    };

    let joined = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if let Some(name) = command_value(&joined, "--require-env") {
        if std::env::var_os(name).is_none() {
            eprintln!("mock-codex-app-server: required environment variable {name} is missing");
            return ExitCode::from(3);
        }
    }

    let scenario = match Scenario::from_path(&scenario_path) {
        Ok(scenario) => scenario,
        Err(error) => {
            eprintln!("mock-codex-app-server: {error}");
            return ExitCode::from(2);
        }
    };

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let result = run_with_logger(stdin.lock(), stdout.lock(), &scenario, |message| {
        eprintln!("mock-codex-app-server: {message}")
    });
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mock-codex-app-server: {error}");
            ExitCode::from(1)
        }
    }
}

fn parse_args() -> std::result::Result<Option<PathBuf>, String> {
    // The production bridge invokes real SSH, whose final argv element is the
    // full remote shell command. The mock can stand in for both `codex` and
    // `ssh`, so recover `--scenario` from that command string as well.
    let joined = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(dir) = command_value(&joined, "--scenario-state") {
        let dir = PathBuf::from(dir);
        let counter = std::fs::read_to_string(dir.join("next"))
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let _ = std::fs::write(dir.join("next"), (counter + 1).to_string());
        return Ok(Some(dir.join(format!("{counter}.json"))));
    }
    if let Some(path) = command_value(&joined, "--scenario") {
        return Ok(Some(PathBuf::from(path)));
    }
    if let Some(path) = std::env::var_os("MOCK_CODEX_SCENARIO") {
        return Ok(Some(PathBuf::from(path)));
    }
    let mut scenario = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        match argument.to_str() {
            // Kodex launches `codex app-server --stdio`; ignore the production
            // command words so the same binary can stand in for `codex`.
            Some("app-server" | "--stdio") => {}
            Some("--scenario") => {
                if scenario.is_some() {
                    return Err("--scenario may only be supplied once".into());
                }
                let path = args
                    .next()
                    .ok_or_else(|| "--scenario requires a file path".to_string())?;
                scenario = Some(PathBuf::from(path));
            }
            Some("--help" | "-h") => return Ok(None),
            Some(argument) => return Err(format!("unsupported argument {argument:?}")),
            None => return Err("arguments must be valid UTF-8".into()),
        }
    }
    scenario
        .map(Some)
        .ok_or_else(|| "missing required --scenario <FILE>".to_string())
}

fn command_value<'a>(joined: &'a str, flag: &str) -> Option<&'a str> {
    let index = joined.find(flag)?;
    let tail = joined[index + flag.len()..]
        .trim_start_matches(|character: char| {
            character == ' ' || character == '\'' || character == '"'
        });
    let token = tail
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|character: char| character == '\'' || character == '"');
    (!token.is_empty()).then_some(token)
}

fn print_usage() {
    eprintln!(
        "Usage: mock-codex-app-server --scenario <FILE>\n\
         Reads client JSONL from stdin and writes only server JSONL to stdout.\n\
         Human-readable diagnostics are written to stderr."
    );
}
