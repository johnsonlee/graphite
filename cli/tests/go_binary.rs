use std::process::{Command, Output};

fn run(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_graphite"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", home)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn go_frontend_is_built_in_even_without_an_installer_or_toolchain() {
    let home = tempfile::tempdir().unwrap();
    let cli = |args: &[&str]| run(home.path(), args);
    let list = cli(&["frontend", "list"]);
    assert!(list.status.success(), "{list:?}");
    assert!(String::from_utf8_lossy(&list.stdout)
        .lines()
        .any(|line| line.starts_with("go\t") && line.ends_with("(via built-in; alias: golang)")));

    let describe = cli(&["frontend", "describe", "golang"]);
    assert!(describe.status.success(), "{describe:?}");
    let data: serde_json::Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(data["name"], "go");
    assert_eq!(data["kind"], "builtin");
    assert_eq!(data["writes"], "persisted-graph");
    assert_eq!(data["aliases"], serde_json::json!(["golang"]));
    assert_eq!(data["inputs"][0], "Go ELF executable");
    let version = cli(&["build", "--lang=go", "--version"]);
    assert!(version.status.success(), "{version:?}");
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("graphite {}", data["version"].as_str().unwrap())
    );

    let install = cli(&["frontend", "install", "go"]);
    assert!(install.status.success(), "{install:?}");
    assert!(String::from_utf8_lossy(&install.stderr).contains("built into graphite"));
    let skip = cli(&["frontend", "install", "go", "--skip-checksum"]);
    assert!(!skip.status.success());
    assert!(String::from_utf8_lossy(&skip.stderr).contains("--skip-checksum requires"));
    let wrong = cli(&["frontend", "install", "golang", "--version", "0.0.0-other"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("cannot be installed separately"));
    assert!(!home.path().join(".graphite").exists());
}

#[test]
fn go_build_rejects_bad_arguments_before_creating_output() {
    let home = tempfile::tempdir().unwrap();
    for (args, message) in [
        (vec!["bin"], "require -o"),
        (vec!["-o", "out"], "require a compiled executable"),
        (vec!["one", "two", "-o", "out"], "exactly one"),
        (
            vec!["bin", "--profile", "-o", "out"],
            "unsupported Go build option: --profile",
        ),
        (
            vec!["bin", "--include", "foo", "-o", "out"],
            "unsupported Go build option: --include",
        ),
        (
            vec!["bin", "--frontend=runner", "-o", "out"],
            "--frontend cannot replace",
        ),
        (
            vec!["bin", "--lang=js", "-o", "out"],
            "specify --lang only once",
        ),
    ] {
        let args = [&["build", "--lang=golang"][..], &args].concat();
        let output = run(home.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{args:?}: {output:?}");
    }
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn invalid_go_binary_does_not_publish_or_replace_an_archive() {
    let home = tempfile::tempdir().unwrap();
    let graph = home.path().join("out.graphite");
    let digest = home.path().join("out.graphite.sha256");
    std::fs::write(home.path().join("--help"), b"package main\nfunc main() {}").unwrap();
    for existing in [false, true] {
        if existing {
            std::fs::write(&graph, b"original").unwrap();
            std::fs::write(&digest, b"original digest").unwrap();
        }
        let output = run(
            home.path(),
            &["build", "--lang", "go", "--output=out", "--", "--help"],
        );
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("could not analyze Go executable --help"),
            "{stderr}"
        );
        assert!(output.stdout.is_empty());
        if existing {
            assert_eq!(std::fs::read(&graph).unwrap(), b"original");
            assert_eq!(std::fs::read(&digest).unwrap(), b"original digest");
        } else {
            assert!(!graph.exists());
            assert!(!digest.exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn go_build_rejects_special_files_before_staging_or_analyzing() {
    let home = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/dev/null", home.path().join("device")).unwrap();
    for path in ["/dev/null", "device"] {
        let output = run(home.path(), &["build", "--lang=go", path, "-o", "out"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains(&format!("expected a Go executable file: {path}")));
    }
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
}
