use anyhow::Result;
use clap::{Parser, Subcommand};
use graphite_benchmark::{pipeline, process, report};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "graphite-benchmark",
    about = "Correctness and OOM gates with report-only base/head timings"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build both revisions, run the fixed workload, and render its report.
    Run(pipeline::RunArgs),
    /// Diagnose a fixed real64 workload using existing graphs (never CI acceptance).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    LocalQuery(graphite_benchmark::native::local_query::LocalQueryArgs),
    /// Screen HEAD against local real64 baselines or collect fresh interleaved comparisons.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    LocalBaseline(graphite_benchmark::native::local_query::baselines::Args),
    /// Verify a retained regression + complex pair without running a benchmark.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    VerifyQueryPair { evidence: PathBuf },
    /// Re-render retained evidence, including after an interrupted run.
    Report {
        #[arg(long)]
        run: PathBuf,
    },
}

fn execute() -> Result<()> {
    process::install_signal_handlers()?;
    let passed = match Cli::parse().command {
        Commands::Run(args) => pipeline::run(&args)?,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Commands::LocalQuery(args) => graphite_benchmark::native::local_query::run(&args)?,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Commands::LocalBaseline(args) => {
            return graphite_benchmark::native::local_query::baselines::run(&args)
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Commands::VerifyQueryPair { evidence } => {
            return graphite_benchmark::native::local_query::baselines::verify_pair(&evidence)
        }
        Commands::Report { run } => pipeline::render(&run)?,
    };
    report::require_success(passed)
}

fn main() {
    if let Err(error) = execute() {
        eprintln!("graphite-benchmark: {error:#}");
        std::process::exit(1);
    }
}
