use clap::{Parser, Subcommand};
use octofhir_ig_publisher::{build_with_site, check, inspect};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "igpub",
    version,
    about = "Inspect, validate and package R4 JSON guides offline",
    after_help = "Also accepts -ig PROJECT -generation-off -no-sushi -tx n/a -no-network."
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
    /// Write output/package.tgz and offline QA, optionally including the HL7 site.
    Build {
        #[arg(default_value = ".")]
        project: PathBuf,
        #[arg(long = "package-dir", value_name = "DIR")]
        packages: Vec<PathBuf>,
        /// FHIR cache with name#version/package directories.
        #[arg(long, value_name = "DIR")]
        package_cache_folder: Option<PathBuf>,
        /// Render the pinned HL7 site with Maki.
        #[arg(long)]
        site: bool,
        /// Use existing generated resources when FSH is present.
        #[arg(long)]
        no_sushi: bool,
        #[arg(long, hide = true)]
        no_network: bool,
        #[arg(long,hide=true,value_parser=["n/a"])]
        tx: Option<String>,
        #[arg(long, hide = true)]
        no_errors: bool,
    },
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
    let mut args: Vec<_> = std::env::args_os().collect();
    let compat = args.get(1).is_some_and(|s| s == "-ig");
    if compat {
        let disabled = args
            .iter()
            .skip(3)
            .filter(|s| *s == "-generation-off")
            .count();
        if args
            .get(2)
            .is_none_or(|s| s.to_string_lossy().starts_with('-'))
            || disabled > 1
            || args.iter().any(|s| s == "--site")
        {
            eprintln!("igpub: expected -ig PROJECT [-generation-off]");
            return ExitCode::from(2);
        }
        args[1] = "build".into();
        args.retain(|s| s != "-generation-off");
        if disabled == 0 {
            args.push("--site".into());
        }
        for arg in args.iter_mut().skip(3) {
            if matches!(
                arg.to_str(),
                Some("-no-sushi" | "-tx" | "-no-network" | "-package-cache-folder" | "-no-errors")
            ) {
                *arg = format!("-{}", arg.to_string_lossy()).into();
            }
        }
    }
    let cli = Cli::parse_from(args);
    let result = match cli.command {
        Command::Build {
            project,
            packages,
            package_cache_folder,
            no_sushi,
            site,
            ..
        } => {
            let Some(cache) = package_cache_folder
                .or_else(|| std::env::home_dir().map(|p| p.join(".fhir/packages")))
            else {
                eprintln!("igpub: specify --package-cache-folder");
                return ExitCode::from(2);
            };
            build_with_site(&project, &cache, &packages, no_sushi, site).await
        }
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
            ExitCode::from(u8::from(!compat && report.error_count() > 0))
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
