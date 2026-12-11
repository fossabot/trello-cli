use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(trello_cli::run(std::env::args_os()).code())
}
