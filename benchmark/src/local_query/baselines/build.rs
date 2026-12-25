//! Build from Git objects. Only downloaded dependencies and sealed binaries
//! are shared. Each invocation gets an empty physical Cargo target directory.
use super::{file_sha, sha, source::output};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

fn rustc() -> Result<String> {
    output(Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into())).arg("-vV"))
}

fn cargo_home() -> Result<PathBuf> {
    env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cargo")))
        .context("Cannot locate Cargo configuration")
}

pub(super) fn environment() -> Result<Value> {
    // Never put raw compiler flags, Cargo config or host names in reports.
    const PREFIXES: &str = "RUST CARGO_BUILD_ CARGO_TARGET_ CARGO_PROFILE_ CARGO_ENCODED_ CC CXX \
                            CFLAGS AR_ LD_ DYLD_ MACOSX_ GRAPHITE_ RAYON_ MALLOC_";
    let vars: BTreeMap<_, _> = env::vars_os()
        .filter(|(name, _)| {
            let name = name.to_string_lossy();
            PREFIXES
                .split_ascii_whitespace()
                .any(|prefix| name.starts_with(prefix))
                || matches!(
                    name.as_ref(),
                    "PATH" | "SDKROOT" | "DEVELOPER_DIR" | "CARGO_HOME" | "LDFLAGS"
                )
        })
        .collect();
    let cargo_home = cargo_home()?;
    let mut config = BTreeMap::new();
    for file in ["config", "config.toml"] {
        let path = cargo_home.join(file);
        if path.try_exists()? {
            config.insert(file, file_sha(&path)?);
        }
    }
    let mut host = json!({
        "build":"git-tree-v1, release, locked, host target, default features",
        "rustc":rustc()?, "cargo":output(Command::new("cargo").arg("-Vv"))?,
        "cc":output(Command::new("cc").arg("--version"))?,
        "os":output(Command::new("uname").arg("-smrv"))?,
        "hostSha256":sha(output(Command::new("uname").arg("-n"))?.as_bytes()),
        "parallelism":std::thread::available_parallelism()?.get(),
        "environmentSha256":sha(format!("{vars:?}").as_bytes()), "cargoConfigSha256":config
    });
    #[cfg(target_os = "macos")]
    {
        host["sdk"] = json!(output(Command::new("xcrun").args([
            "--sdk",
            "macosx",
            "--show-sdk-version"
        ]))?);
        host["hardware"] = json!(output(Command::new("sysctl").args([
            "-n",
            "machdep.cpu.brand_string",
            "hw.memsize",
            "hw.logicalcpu"
        ]))?);
    }
    #[cfg(target_os = "linux")]
    {
        let cpu = fs::read_to_string("/proc/cpuinfo")?;
        let mem = fs::read_to_string("/proc/meminfo")?;
        host["hardware"] = json!({
            "cpu": cpu.lines().find(|s| s.starts_with("model name") || s.starts_with("CPU part")).context("Missing CPU model")?,
            "memory": mem.lines().find(|s| s.starts_with("MemTotal:")).context("Missing RAM size")?
        });
    }
    Ok(host)
}

fn location(root: &Path, tree: &str, controller: bool) -> Result<(PathBuf, &'static str)> {
    ensure!(
        tree.len() == 40 && tree.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid tree"
    );
    let name = if controller {
        "graphite-benchmark"
    } else {
        "graphite"
    };
    Ok((root.join(format!("{tree}-{name}")), name))
}

fn scratch(root: &Path) -> Result<tempfile::TempDir> {
    // The caller holds the lock. Reuse a *name* for reproducible paths,
    // never an existing target, even after a crash with an orphan compiler.
    let mut name = "building".to_owned();
    for slot in 1u32.. {
        match tempfile::Builder::new()
            .prefix(&name)
            .rand_bytes(0)
            .tempdir_in(root)
        {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                name = format!("building-{slot}")
            }
            result => return Ok(result?),
        }
    }
    unreachable!()
}

pub(super) fn cached(root: &Path, tree: &str, controller: bool) -> Result<PathBuf> {
    let (dir, name) = location(root, tree, controller)?;
    let binary = dir.join(name);
    let seal = dir.join("sha256");
    let metadata = fs::symlink_metadata(&binary)?;
    ensure!(
        !dir.is_symlink()
            && metadata.is_file()
            && metadata.permissions().mode() & 0o111 != 0
            && fs::symlink_metadata(&seal)?.is_file()
            && fs::read_to_string(seal)? == format!("{} {tree} {name}", file_sha(&binary)?),
        "Invalid cached binary in {}",
        dir.display()
    );
    Ok(binary)
}

pub(super) fn binary(root: &Path, tree: &str, controller: bool) -> Result<PathBuf> {
    let (dir, name) = location(root, tree, controller)?;
    if dir.try_exists()? {
        return cached(root, tree, controller);
    }
    let host = rustc()?
        .lines()
        .find_map(|s| s.strip_prefix("host: ").map(str::to_owned))
        .context("Missing rustc host")?;
    ensure!(
        !host.is_empty()
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "Invalid host"
    );
    // Git's common directory may be inside a dirty main checkout. Cargo
    // searches parent directories for overrides even in an archived tree.
    let home = cargo_home()?;
    for ancestor in root.ancestors() {
        let config = ancestor.join(".cargo");
        ensure!(
            config == home
                || (!config.join("config").try_exists()?
                    && !config.join("config.toml").try_exists()?),
            "Unexpected Cargo configuration inherited from {}",
            config.display()
        );
    }
    let scratch = scratch(root)?;
    let work = scratch.path();
    let src = work.join("source");
    let archive = work.join("source.tar");
    let target = work.join("target");
    let publish = work.join("publish");
    for path in [&src, &target, &publish] {
        fs::create_dir(path)?;
    }
    output(
        Command::new("git")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args(["archive", "--format=tar", "--output"])
            .arg(&archive)
            .arg(tree),
    )?;
    output(
        Command::new("tar")
            .current_dir(&src)
            .arg("-xf")
            .arg(&archive),
    )?;
    let package = if controller { name } else { "graphite-cli" };
    let status = Command::new("cargo")
        .current_dir(&src)
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_BUILD_BUILD_DIR", &target)
        .args(["build", "--release", "--locked", "--target", &host])
        .args(["-p", package])
        .status()?;
    ensure!(
        status.success() && !crate::process::is_cancelled(),
        "Failed building {name} for {tree}"
    );
    let built = target.join(host).join("release").join(name);
    fs::copy(&built, publish.join(name))?;
    fs::write(
        publish.join("sha256"),
        format!("{} {tree} {name}", file_sha(&built)?),
    )?;
    fs::rename(publish, dir)?;
    cached(root, tree, controller)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_build_is_preserved_and_never_reused() -> Result<()> {
        let root = tempfile::tempdir()?;
        let old = scratch(root.path())?.keep();
        fs::write(old.join("partial"), "old")?;
        let fresh = scratch(root.path())?;
        assert_ne!(fresh.path(), old);
        assert!(!fresh.path().join("partial").exists());
        assert_eq!(fs::read_to_string(old.join("partial"))?, "old");
        Ok(())
    }

    #[test]
    fn seal_binds_tree_role_and_executable_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let tree = "a".repeat(40);
        let (dir, name) = location(root.path(), &tree, false)?;
        fs::create_dir(&dir)?;
        let binary = dir.join(name);
        fs::write(&binary, "original")?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        let hash = file_sha(&binary)?;
        let seal = dir.join("sha256");
        for wrong in [
            format!("{hash} {tree} graphite-benchmark"),
            format!("{hash} {} {name}", "b".repeat(40)),
        ] {
            fs::write(&seal, wrong)?;
            assert!(cached(root.path(), &tree, false).is_err());
        }
        fs::write(&seal, format!("{hash} {tree} {name}"))?;
        assert_eq!(cached(root.path(), &tree, false)?, binary);
        fs::write(&binary, "replaced")?;
        assert!(cached(root.path(), &tree, false).is_err());
        assert!(cached(root.path(), "../../elsewhere", false).is_err());
        Ok(())
    }
}
