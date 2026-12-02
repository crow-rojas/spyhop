// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The `spyhop` binary: `spyhop check` today; `spyhop agent` and `spyhop mcp` in later plan tasks.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use spyhop_core::config::{Fleet, Os, SelectedBy};

#[derive(Parser)]
#[command(
    version,
    about = "Watch over and arrange the machines your coding agents run on"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate fleet.toml and print the resolved section for this machine.
    Check {
        /// Path to fleet.toml [default: $SPYHOP_CONFIG, else the platform path]
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
        /// Machine section to resolve [default: the machine of this OS whose host name matches]
        #[arg(long, value_name = "NAME")]
        machine: Option<String>,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check { config, machine } => check(config, machine.as_deref()),
    }
}

/// Where the agent looks for the file when neither `--config` nor `SPYHOP_CONFIG` is set.
fn default_config_path() -> PathBuf {
    if cfg!(windows) {
        let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
        PathBuf::from(base).join("Spyhop").join("fleet.toml")
    } else {
        PathBuf::from("/etc/spyhop/fleet.toml")
    }
}

fn check(config: Option<PathBuf>, machine: Option<&str>) -> ExitCode {
    let path = config
        .or_else(|| std::env::var_os("SPYHOP_CONFIG").map(PathBuf::from))
        .unwrap_or_else(default_config_path);

    let fleet = match Fleet::load(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };

    let hostname = gethostname::gethostname().to_string_lossy().into_owned();
    let selected = match fleet.select(machine, &hostname, Os::current()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{}: valid, but {e}", path.display());
            return ExitCode::FAILURE;
        }
    };

    let by = match selected.by {
        SelectedBy::Flag => "--machine".to_owned(),
        SelectedBy::Hostname => format!("host name {hostname:?}"),
    };
    println!(
        "{}: ok, {} machine(s)",
        path.display(),
        fleet.machines.len()
    );
    println!("# picked by {by}");
    // Only this machine's section: `[auth].allow` logins are not printed.
    let mut table = toml::Table::new();
    let section = toml::Table::try_from(selected.machine).expect("a validated machine serializes");
    let mut machines = toml::Table::new();
    machines.insert(selected.name.to_owned(), section.into());
    table.insert("machines".into(), machines.into());
    print!("{}", toml::to_string(&table).expect("a table serializes"));
    ExitCode::SUCCESS
}
