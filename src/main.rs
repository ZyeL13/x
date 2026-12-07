use clap::Parser;
use sq_alpha::{
    app::commands::{self, Cli},
    observability,
};

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    if let Err(error) = observability::init_json().and_then(|()| commands::execute(cli)) {
        eprintln!("{error}");
        return std::process::ExitCode::from(error.exit_code());
    }
    std::process::ExitCode::SUCCESS
}
