// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

//! The `spyhop` binary: `spyhop check`, `spyhop agent` and `spyhop mcp`.

mod agent;
#[cfg(not(any(target_os = "linux", windows)))]
mod basic;
mod game;
mod mcp;
mod metrics;
mod peers;
mod server;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use spyhop_core::config::{Fleet, Os, Selected, SelectedBy};

#[derive(Parser)]
#[command(
    version,
    about = "Watch over and arrange the machines your coding agents run on"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct ConfigArgs {
    /// Path to fleet.toml [default: $SPYHOP_CONFIG, else the platform path]
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Machine section to use [default: the machine of this OS whose host name matches]
    #[arg(long, value_name = "NAME")]
    machine: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Validate fleet.toml and print the resolved section for this machine.
    Check(ConfigArgs),
    /// Windows: try the virtual desktop calls in this process and print what they saw. The agent
    /// runs it as a child process before trusting winvd (spec §15 risk 1).
    #[command(hide = true)]
    DesktopsProbe,
    /// Run the agent: serve this machine on 127.0.0.1:<port> and the tailnet socket.
    Agent(ConfigArgs),
    /// Print the windows the rules see and the rule each matches, without moving anything.
    Windows(ConfigArgs),
    /// Serve the read-only MCP tools on stdin/stdout, reading the local agent.
    Mcp(McpArgs),
}

#[derive(clap::Args)]
struct McpArgs {
    /// The local agent's port [default: [auth].port of fleet.toml if readable, else 7307]
    #[arg(long)]
    port: Option<u16>,
    /// Path to fleet.toml, read only for the port [default: $SPYHOP_CONFIG, else the platform path]
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check(args) => check(&args),
        Command::DesktopsProbe => desktops_probe(),
        Command::Agent(args) => agent(&args),
        Command::Windows(args) => windows(&args),
        Command::Mcp(args) => mcp(&args),
    }
}

/// stdout carries the MCP protocol, so logs go to stderr and only warnings by default.
fn mcp(args: &McpArgs) -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SPYHOP_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let port = args.port.unwrap_or_else(|| {
        let path = args
            .config
            .clone()
            .or_else(|| std::env::var_os("SPYHOP_CONFIG").map(PathBuf::from))
            .unwrap_or_else(default_config_path);
        let Ok(fleet) = Fleet::load(&path) else {
            return spyhop_core::config::DEFAULT_PORT;
        };
        // This machine's port when its section can be picked by host name.
        let hostname = gethostname::gethostname().to_string_lossy().into_owned();
        fleet
            .select(None, &hostname, Os::current())
            .map_or(fleet.auth.port, |s| s.machine.port(&fleet.auth))
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    match runtime.block_on(mcp::serve_stdio(port)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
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

/// Loads the file and picks this machine's section; errors are printed and become `None`.
fn load(args: &ConfigArgs) -> Option<(PathBuf, Fleet, String)> {
    let path = args
        .config
        .clone()
        .or_else(|| std::env::var_os("SPYHOP_CONFIG").map(PathBuf::from))
        .unwrap_or_else(default_config_path);
    match Fleet::load(&path) {
        Ok(fleet) => Some((
            path,
            fleet,
            gethostname::gethostname().to_string_lossy().into_owned(),
        )),
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            None
        }
    }
}

fn select<'a>(
    path: &std::path::Path,
    fleet: &'a Fleet,
    args: &'a ConfigArgs,
    hostname: &str,
) -> Option<Selected<'a>> {
    fleet
        .select(args.machine.as_deref(), hostname, Os::current())
        .map_err(|e| eprintln!("{}: valid, but {e}", path.display()))
        .ok()
}

fn check(args: &ConfigArgs) -> ExitCode {
    let Some((path, fleet, hostname)) = load(args) else {
        return ExitCode::FAILURE;
    };
    let Some(selected) = select(&path, &fleet, args, &hostname) else {
        return ExitCode::FAILURE;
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
    let section = toml::Table::try_from(selected.machine).expect("a validated machine serializes");
    let mut machines = toml::Table::new();
    machines.insert(selected.name.to_owned(), section.into());
    let mut table = toml::Table::new();
    table.insert("machines".into(), machines.into());
    print!("{}", toml::to_string(&table).expect("a table serializes"));
    ExitCode::SUCCESS
}

fn agent(args: &ConfigArgs) -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SPYHOP_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let Some((path, fleet, hostname)) = load(args) else {
        return ExitCode::FAILURE;
    };
    let Some(selected) = select(&path, &fleet, args, &hostname) else {
        return ExitCode::FAILURE;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    match runtime.block_on(agent::run(&fleet, selected)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn windows(args: &ConfigArgs) -> ExitCode {
    let Some((path, fleet, hostname)) = load(args) else {
        return ExitCode::FAILURE;
    };
    let Some(selected) = select(&path, &fleet, args, &hostname) else {
        return ExitCode::FAILURE;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    match runtime.block_on(agent::list_windows(selected)) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn desktops_probe() -> ExitCode {
    match spyhop_windows::vdesk::probe() {
        Ok(result) => {
            println!(
                "{}",
                serde_json::to_string(&result).expect("probe result serializes")
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn desktops_probe() -> ExitCode {
    eprintln!("desktops-probe is for Windows agents");
    ExitCode::FAILURE
}
