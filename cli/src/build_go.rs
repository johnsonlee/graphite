//! Build one Go executable in process and publish it using the shell's archive policy.

use crate::build_args;
use crate::build_output::{Publication, Stage};
use std::ffi::OsString;
use std::path::Path;

pub(crate) const INPUTS: [&str; 3] = [
    "Go ELF executable",
    "Go Mach-O executable",
    "Go PE executable",
];

pub(crate) fn run(args: &[OsString], output: Option<&Path>) -> i32 {
    if build_args::walk(args).any(|arg| arg.flag("--help") || arg.flag("-h")) {
        println!(
            "Usage: graphite build [--lang go] <BINARY> -o <OUTPUT>\n\n\
             Read a compiled Go executable without running it. The Go frontend is built in.\n\
             Supported inputs: {} (Go 1.18+, amd64 or arm64).\n\
             Use -o or --output to name the .graphite archive.",
            INPUTS.join(", ")
        );
        return 0;
    }
    if build_args::walk(args).any(|arg| arg.flag("--version") || arg.flag("-V")) {
        println!("graphite {}", crate::VERSION);
        return 0;
    }
    let Some(output) = output else {
        eprintln!("Error: Go builds require -o <OUTPUT> (a .graphite archive)");
        return 2;
    };
    let input = match binary_input(args) {
        Ok(input) => input,
        Err(error) => {
            eprintln!("Error: {error}");
            return 2;
        }
    };
    match build(input, output) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error}");
            1
        }
    }
}

fn binary_input(args: &[OsString]) -> Result<&Path, String> {
    let mut input = None;
    for arg in build_args::walk(args) {
        if matches!(arg.name, Some("-o" | "--output")) {
            continue;
        }
        if !arg.positional {
            let flag = arg.raw.to_string_lossy();
            return Err(format!("unsupported Go build option: {flag}"));
        }
        if input.replace(Path::new(arg.raw)).is_some() {
            return Err("Go builds accept exactly one compiled executable".into());
        }
    }
    input.ok_or_else(|| "Go builds require a compiled executable".into())
}

fn build(input: &Path, output: &Path) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!(
            "expected a Go executable file: {}",
            input.display()
        ));
    }
    let publication = Publication::inspect(output)?;
    let stage =
        Stage::new(output).map_err(|e| format!("could not stage {}: {e}", output.display()))?;
    let path = input.display();
    graphite_native::build(input, &stage.graph())
        .map_err(|e| format!("could not analyze Go executable {path}: {e}"))?;
    stage.pack(output, publication)
}
