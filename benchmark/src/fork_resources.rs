//! Place each JMH fork into its own CPU accounting domain before exec.
//! A missing delegation is evidence about observability, not a build failure.
use crate::process::ProcessSpec;
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

const WRAPPER: &str = include_str!("../jvm/fork-resource-launcher.sh");
pub(crate) struct Forks {
    root: Option<PathBuf>,
    output: PathBuf,
}
impl Forks {
    pub fn configure(dir: &Path, spec: &mut ProcessSpec) -> Self {
        let mut account = Self {
            root: None,
            output: dir.into(),
        };
        if !cfg!(target_os = "linux") {
            return account;
        }
        #[cfg(target_os = "linux")]
        {
            let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            if ticks > 0 {
                spec.env
                    .insert("GRAPHITE_PHASE_CLK_TCK".into(), ticks.to_string().into());
            }
        }
        let create = (|| -> Result<PathBuf> {
            let parent = if let Some(explicit) =
                std::env::var_os("GRAPHITE_BENCHMARK_CGROUP_PARENT")
            {
                PathBuf::from(explicit)
            } else {
                let membership = fs::read_to_string("/proc/self/cgroup")?;
                let path = membership
                    .lines()
                    .find_map(|l| l.strip_prefix("0::/"))
                    .context("missing cgroup v2 membership")?;
                let parent = Path::new("/sys/fs/cgroup").join(path);
                ensure!(fs::read_to_string(parent.join("cgroup.procs"))?.lines().any(|p|p.parse::<u32>()==Ok(std::process::id())),"cannot resolve this cgroup mount; supply a delegated GRAPHITE_BENCHMARK_CGROUP_PARENT");
                parent
            };
            ensure!(
                parent.join("cgroup.controllers").is_file(),
                "not a cgroup v2 directory"
            );
            let root = parent.join(format!(
                "graphite-jmh-{}-{}",
                std::process::id(),
                dir.file_name().unwrap().to_string_lossy()
            ));
            fs::create_dir(&root)
                .with_context(|| format!("create dedicated cgroup {}", root.display()))?;
            Ok(root)
        })();
        match create {
            Ok(root) => {
                spec.env
                    .insert("GRAPHITE_PHASE_ROOT".into(), root.as_os_str().to_owned());
                account.root = Some(root);
            }
            Err(e) => {
                spec.env
                    .insert("GRAPHITE_PHASE_ERROR".into(), format!("{e:#}").into());
            }
        }
        if account.root.is_some() {
            let wrapper = dir.join("fork-resource-launcher.sh");
            let install = (|| -> Result<()> {
                fs::write(&wrapper, WRAPPER)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))?;
                }
                Ok(())
            })();
            match install {
                Ok(()) => {
                    spec.env.insert(
                        "GRAPHITE_PHASE_JAVA_FILE".into(),
                        dir.join("launcher-java.path").into_os_string(),
                    );
                    spec.args.extend(["-jvm".into(), wrapper.into_os_string()]);
                }
                Err(error) => {
                    spec.env.remove(std::ffi::OsStr::new("GRAPHITE_PHASE_ROOT"));
                    spec.env.insert(
                        "GRAPHITE_PHASE_ERROR".into(),
                        format!("install fork launcher: {error:#}").into(),
                    );
                }
            }
        }
        account
    }
    fn cleanup(&self) -> Result<()> {
        if let Some(root) = &self.root {
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && entry.file_name().to_string_lossy().starts_with("fork-")
                {
                    fs::remove_dir(entry.path()).context("remove empty fork cgroup")?;
                }
            }
            fs::remove_dir(root)?;
        }
        Ok(())
    }
}
impl Drop for Forks {
    fn drop(&mut self) {
        if let Err(e) = self.cleanup() {
            let _ = fs::write(
                self.output.join("resource-cleanup-error.log"),
                format!("{e:#}"),
            );
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, process::Command, time::Duration};

    #[test]
    fn undelegated_launcher_never_inherits_phase_accounting() {
        const NAME: &str =
            "fork_resources::tests::undelegated_launcher_never_inherits_phase_accounting";
        const CHILD: &str = "GRAPHITE_TEST_AMBIENT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Isolate the intentionally poisoned environment from concurrent Rust tests.
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME])
                .env(CHILD, "1")
                .env("GRAPHITE_BENCHMARK_CGROUP_PARENT", "/dev/null")
                .env("GRAPHITE_PHASE_ROOT", "/sys/fs/cgroup")
                .env("GRAPHITE_PHASE_LEAF", "/sys/fs/cgroup")
                .env("GRAPHITE_PHASE_ERROR", "fake-success")
                .env("GRAPHITE_PHASE_CLK_TCK", "stale-clock")
                .env("GRAPHITE_PHASE_JAVA_FILE", "/dev/null")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphite-ambient-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut spec = ProcessSpec {
            label: "ambient JMH launcher".into(),
            program: "/usr/bin/env".into(),
            args: vec![],
            cwd: None,
            env: BTreeMap::new(),
            stdout: dir.join("environment"),
            stderr: dir.join("stderr"),
            timeout: Duration::from_secs(5),
        };
        let _forks = Forks::configure(&dir, &mut spec);
        assert!(
            spec.args.is_empty(),
            "unavailable delegation installed a JVM wrapper"
        );
        assert!(crate::process::run(&spec).unwrap().success);
        let environment = fs::read_to_string(&spec.stdout).unwrap();
        let internal: Vec<_> = environment
            .lines()
            .filter(|s| s.starts_with("GRAPHITE_PHASE_"))
            .collect();
        if cfg!(target_os = "linux") {
            assert_eq!(internal.len(), 2);
            assert!(internal.contains(&"GRAPHITE_PHASE_ERROR=not a cgroup v2 directory"));
            let clock = format!("GRAPHITE_PHASE_CLK_TCK={}", unsafe {
                libc::sysconf(libc::_SC_CLK_TCK)
            });
            assert!(internal.contains(&clock.as_str()));
        } else {
            assert!(internal.is_empty());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
