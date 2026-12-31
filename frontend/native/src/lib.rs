//! Binary-only Go program analysis. Inputs are data, never subprocesses.
mod facts;
mod flow;
mod image;
mod pcln;
mod types;

use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::io::Read;
use std::path::Path;

/// Limit auto-detection to native containers. In particular, a JAR or APK should
/// never be read into memory just to decide whether to run the JVM frontend.
pub fn is_go_binary(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0; 4];
    if file.read_exact(&mut magic).is_err()
        || !(magic == *b"\x7fELF" || magic == [0xcf, 0xfa, 0xed, 0xfe] || &magic[..2] == b"MZ")
    {
        return false;
    }
    image::recognizes(&object::read::ReadCache::new(file))
}

/// Create an unpublished graph directory. The CLI owns archive publication.
pub fn build(input: &Path, output: &Path) -> Result<(), String> {
    let bytes = std::fs::read(input).map_err(|err| err.to_string())?;
    let image = image::parse(&bytes)?;
    let end = image.text_start + image.text.len() as u64;
    let table = pcln::Table::parse(image.pcln, image.text_start, end)?;
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(&bytes) {
        write!(digest, "{byte:02x}").unwrap();
    }
    let inventory = facts::extract(&image, &table, &digest)?;
    graphite_storage::interchange::import_facts(inventory, output).map_err(|err| err.to_string())
}
