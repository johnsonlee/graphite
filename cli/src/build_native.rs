//! Format-based routing for the built-in binary image producer.
use crate::build_args;
use crate::build_output::{Publication, Stage};
use graphite_native::Format;
use std::ffi::OsString;
use std::path::Path;

pub(crate) enum Route {
    Existing(Vec<OsString>),
    Native(Format, Vec<OsString>),
}
pub(crate) fn route(args: &[OsString]) -> Result<Route, String> {
    let option = build_args::input_format_option(args)?;
    let explicit = option.is_some();
    let selected = option
        .as_ref()
        .and_then(|a| a.value)
        .map(|s| s.to_str().ok_or("--input-format requires a format name"))
        .transpose()?;
    let format = match selected {
        None | Some("auto") => None,
        Some(s) => Some(Format::parse(s).map_err(|e| e.to_string())?),
    };
    let forwarded = option.map_or_else(|| args.to_vec(), |a| a.without(args));
    if build_args::language_option(&forwarded)?.is_some()
        || build_args::frontend_option(&forwarded)?.is_some()
    {
        if explicit {
            return Err("--input-format cannot be combined with --lang or --frontend".into());
        }
        return Ok(Route::Existing(forwarded));
    }
    if let Some(format) = format {
        return Ok(Route::Native(format, forwarded));
    }
    let input = build_args::walk(&forwarded).find(|a| a.positional);
    let format = input.and_then(|a| graphite_native::detect(Path::new(a.raw)));
    Ok(if let Some(format) = format {
        Route::Native(format, forwarded)
    } else {
        Route::Existing(forwarded)
    })
}
pub(crate) fn run(format: Format, args: &[OsString]) -> Result<(), String> {
    if build_args::requests_help_or_version(args) {
        println!(
            "graphite build --input-format {} <input> -o <output.graphite>",
            format.name()
        );
        return Ok(());
    }
    let out = build_args::output_option(args)?.ok_or("native image builds require -o <output>")?;
    let path = Path::new(out.value.expect("validated output"));
    let remaining = out.without(args);
    let debug = build_args::debug_image_option(&remaining)?;
    let debug_path = debug
        .as_ref()
        .and_then(|option| option.value)
        .map(std::path::PathBuf::from);
    let remaining = debug.map_or_else(|| remaining.clone(), |option| option.without(&remaining));
    let mut args = build_args::walk(&remaining);
    let input = args
        .next()
        .filter(|a| a.positional)
        .ok_or("native input requires one file")?;
    if args.next().is_some() {
        return Err("native input accepts one file and -o <output>".into());
    }
    let publication = Publication::inspect(path)?;
    let stage = Stage::new(path).map_err(|e| e.to_string())?;
    graphite_native::build(
        format,
        Path::new(input.raw),
        debug_path.as_deref(),
        &stage.graph(),
    )
    .map_err(|e| format!("{e:#}"))?;
    stage.pack(path, publication)
}
pub(crate) fn describe() -> serde_json::Value {
    serde_json::json!({
        "name": "graphite-native",
        "kind": "built-in",
        "version": env!("CARGO_PKG_VERSION"),
        "input_formats": ["elf", "macho", "ipa", "apk-native"],
        "selector": "--input-format",
        "writes": "persisted-graph",
        "capabilities": [
            "graphite.dataset/1", "package-members", "architecture-slices",
            "load-dependencies", "symbol-tables", "imports", "exports",
            "section-relocations", "dSYM-UUID-architecture-correspondence"
        ],
        "limitations": ["original stripped symbols", "call analysis", "source recovery", "runtime binding"]
    })
}
