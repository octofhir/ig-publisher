use clap::{Parser, Subcommand};
use octofhir_ig_publisher::{check, inspect};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "igpub",
    version,
    about = "Inspect FHIR guides and validate local R4 examples offline",
    after_help = "Publication is not implemented. No output files are written."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Emit one structured report on stdout.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect ig.ini and report inputs without running any project scripts.
    Doctor {
        #[arg(default_value = ".")]
        project: PathBuf,
    },
    /// Check R4 JSON examples against core and local profiles.
    Check {
        #[arg(default_value = ".")]
        project: PathBuf,
        /// Unpacked dependency directory containing package.json (repeatable).
        #[arg(long = "package-dir", value_name = "DIR")]
        packages: Vec<PathBuf>,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Doctor { project } => inspect(&project),
        Command::Check { project, packages } => check(&project, &packages).await,
    };
    match result {
        Ok(report) => {
            if cli.json {
                println!("{}", serde_json::to_string(&report).unwrap())
            } else {
                print!("{report}")
            }
            ExitCode::from(u8::from(report.error_count() > 0))
        }
        Err(err) => {
            if cli.json {
                println!("{}", serde_json::json!({"error":format!("{err:#}")}))
            } else {
                eprintln!("igpub: {err:#}")
            }
            ExitCode::from(2)
        }
    }
}
