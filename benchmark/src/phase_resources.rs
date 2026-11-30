//! Linux kernel observations for one server process. No sampling or threshold decisions.
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    time::Instant,
};

#[derive(Serialize)]
struct Cpu {
    pid: u32,
    start_ticks: u64,
    user_ticks: u64,
    system_ticks: u64,
    ticks_per_second: u64,
}
#[cfg(not(target_os = "linux"))]
fn cpu(_pid: u32) -> Result<Cpu> {
    anyhow::bail!("Linux procfs required")
}
#[cfg(target_os = "linux")]
fn cpu(pid: u32) -> Result<Cpu> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, tail) = raw.rsplit_once(')').context("invalid proc stat")?;
    let fields: Vec<_> = tail.split_whitespace().collect();
    let n = |i: usize| -> Result<u64> {
        Ok(fields.get(i).copied().context("short proc stat")?.parse()?)
    };
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    ensure!(ticks > 0, "invalid CLK_TCK");
    Ok(Cpu {
        pid,
        start_ticks: n(19)?,
        user_ticks: n(11)?,
        system_ticks: n(12)?,
        ticks_per_second: ticks as u64,
    })
}
fn status_bytes(status: &str, key: &str) -> Result<u64> {
    let mut fields = status
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .with_context(|| format!("missing {key}"))?
        .split_whitespace();
    let kib = fields.next().context("missing RSS value")?.parse::<u64>()?;
    ensure!(
        fields.next() == Some("kB") && fields.next().is_none(),
        "unknown RSS units"
    );
    kib.checked_mul(1024).context("RSS overflow")
}

fn rss_snapshot(status: &str) -> Result<Value> {
    let mut result = serde_json::Map::new();
    for key in ["VmRSS", "RssAnon", "RssFile", "RssShmem"] {
        result.insert(key.into(), Value::from(status_bytes(status, key)?));
    }
    Ok(Value::Object(result))
}
pub(crate) struct Window {
    pid: u32,
    boot_id: Option<String>,
    launch: bool,
    before: Result<Cpu>,
    rss_begin: Result<Value>,
    reset: Result<()>,
    start: Instant,
}
impl Window {
    pub fn begin(pid: u32, launch: bool) -> Self {
        let start = Instant::now();
        let before = cpu(pid);
        let rss_begin = fs::read_to_string(format!("/proc/{pid}/status"))
            .map_err(anyhow::Error::from)
            .and_then(|status| rss_snapshot(&status));
        let reset = if !launch && before.is_ok() {
            fs::write(format!("/proc/{pid}/clear_refs"), b"5").context("reset VmHWM")
        } else {
            Ok(())
        };
        Self {
            pid,
            boot_id: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .ok()
                .map(|v| v.trim().to_string()),
            launch,
            before,
            rss_begin,
            reset,
            start,
        }
    }
    pub fn finish(&self) -> Value {
        let stat = cpu(self.pid);
        let readings = (|| -> Result<Value> {
            let a = self.before.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
            let b = stat?;
            ensure!(a.start_ticks == b.start_ticks, "PID reused");
            let user = b
                .user_ticks
                .checked_sub(if self.launch { 0 } else { a.user_ticks })
                .context("user CPU regressed")?;
            let system = b
                .system_ticks
                .checked_sub(if self.launch { 0 } else { a.system_ticks })
                .context("system CPU regressed")?;
            let status = fs::read_to_string(format!("/proc/{}/status", self.pid));
            let checked_status = || status.as_deref().map_err(|e| anyhow::anyhow!("{e:#}"));
            let rss_end = checked_status().and_then(rss_snapshot);
            let rss = self
                .reset
                .as_ref()
                .map_err(|e| anyhow::anyhow!("{e:#}"))
                .and_then(|()| status_bytes(checked_status()?, "VmHWM"));
            ensure!(
                cpu(self.pid)?.start_ticks == a.start_ticks,
                "PID changed while reading peak"
            );
            Ok(
                json!({"cpuBefore":a,"cpuAfter":b,"cpuSeconds":(user as f64+system as f64)/a.ticks_per_second as f64,"peakProcessRssBytes":rss.as_ref().ok(),"peakError":rss.err().map(|e|format!("{e:#}")),
                    "rssBeginBytes":self.rss_begin.as_ref().ok(),"rssBeginError":self.rss_begin.as_ref().err().map(ToString::to_string),
                    "rssEndBytes":rss_end.as_ref().ok(),"rssEndError":rss_end.err().map(|e|format!("{e:#}"))}),
            )
        })();
        json!({"pid":self.pid,"pidStartTicks":self.before.as_ref().ok().map(|a|a.start_ticks),"bootId":self.boot_id,"observerElapsedNs":self.start.elapsed().as_nanos(),"fromLaunch":self.launch,
        "cpuScope":"server process, all threads","rssSource":"Linux proc VmHWM","observation":readings.as_ref().ok(),
        "unavailable":readings.as_ref().err().map(|e|format!("{e:#}"))})
    }
}

// Resource receipts are independent of semantic and heap gates. A missing or
// unreadable receipt is visible in each arm's suite report.
fn write_receipt(path: &std::path::Path, data: &Value) {
    if let Err(error) = fs::write(path, data.to_string()) {
        eprintln!(
            "Could not save phase resources at {}: {error}",
            path.display()
        );
    }
}

pub(crate) struct Load {
    window: Window,
    output: PathBuf,
    finished: bool,
}
impl Load {
    pub fn begin(pid: u32, output: PathBuf) -> Self {
        Self {
            window: Window::begin(pid, true),
            output,
            finished: false,
        }
    }
    pub fn finish(&mut self, valid: bool) {
        self.finished = true;
        write_receipt(
            &self.output,
            &json!({
                "stage":"load",
                "boundary":"process launch through fully validated registry",
                "executionValid":valid,
                "sample":self.window.finish(),
                "performanceAcceptance":false
            }),
        );
    }
}
impl Drop for Load {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(false);
        }
    }
}

/// A single observer at the last complete body across all workers. File I/O and
/// semantic checking stay outside the end sample and still determine validity.
pub(crate) struct Bodies {
    expected: usize,
    completed: AtomicUsize,
    window: Window,
    end: OnceLock<Value>,
}
impl Bodies {
    pub fn new(pid: u32, expected: usize) -> Self {
        Self {
            expected,
            completed: AtomicUsize::new(0),
            window: Window::begin(pid, false),
            end: OnceLock::new(),
        }
    }
    pub fn complete(&self) {
        if self.completed.fetch_add(1, Ordering::AcqRel) + 1 == self.expected {
            self.end.get_or_init(|| self.window.finish());
        }
    }
    pub fn save(&self, path: PathBuf, stage: &str, valid: bool) {
        let data = json!({"stage":stage,"boundary":"before dispatch through final fully consumed HTTP body","expected":self.expected,"consumed":self.completed.load(Ordering::Acquire),"executionValid":valid,"sample":self.end.get(),"performanceAcceptance":false});
        write_receipt(&path, &data);
    }
}

/// Keep raw receipts (including failed observations) and publish usable numbers
/// only for a completed stage in a valid arm. This does not decide correctness.
pub(crate) fn report(arm: &str, stage: &str, path: PathBuf, arm_valid: bool) -> Value {
    let receipt: Result<Value> = (|| Ok(serde_json::from_slice(&fs::read(&path)?)?))();
    let reason = receipt.as_ref().err().map(|error| format!("{error:#}"));
    let raw = receipt.unwrap_or(Value::Null);
    let payload = if stage == "build-save-real64" {
        &raw
    } else {
        &raw["sample"]["observation"]
    };
    let valid = arm_valid && raw["executionValid"] == true;
    let metric = |name: &str| {
        if valid && payload[name].is_number() {
            payload[name].clone()
        } else {
            Value::Null
        }
    };
    let boundary_rss = |key: &str| {
        if valid && payload[key].is_object() {
            payload[key].clone()
        } else {
            Value::Null
        }
    };
    json!({"arm":arm,"stage":stage,"executionValid":valid,"receipt":path,
        "cpuSeconds":metric("cpuSeconds"),"cpuScope":if stage == "build-save-real64" {"fork and descendants"} else {"server process"},
        "forkProcessCpuSeconds":metric("forkProcessCpuSeconds"),"peakProcessRssBytes":metric("peakProcessRssBytes"),
        "rssBeginBytes":boundary_rss("rssBeginBytes"),"rssEndBytes":boundary_rss("rssEndBytes"),
        "error":reason,"raw":raw,"performanceAcceptance":false})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn output(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("graphite-phase-{}-{name}.json", std::process::id()))
    }

    #[test]
    fn rss_boundaries_and_fork_only_cpu_remain_separate_from_peak_and_total() {
        let status = "VmHWM: 50 kB\nVmRSS: 20 kB\nRssFile: 7 kB\nRssAnon: 10 kB\nRssShmem: 3 kB\n";
        let end = rss_snapshot(status).unwrap();
        assert_eq!(end["RssFile"], 7168);
        assert_eq!(status_bytes(status, "VmHWM").unwrap(), 51200);
        assert!(rss_snapshot(&status.replace("RssFile:", "Unused:")).is_err());
        let path = output("fork-scope");
        write_receipt(
            &path,
            &json!({"executionValid":true,"forkProcessCpuSeconds":0.75,"peakProcessRssBytes":51200,"rssEndBytes":end}),
        );
        let result = report("head", "build-save-real64", path.clone(), true);
        assert!(result["cpuSeconds"].is_null());
        assert_eq!(result["forkProcessCpuSeconds"], 0.75);
        assert_eq!(result["rssEndBytes"]["RssAnon"], 10240);
        assert_eq!(result["peakProcessRssBytes"], 51200);
        let failed = report("head", "build-save-real64", path.clone(), false);
        assert!(failed["forkProcessCpuSeconds"].is_null() && failed["rssEndBytes"].is_null());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn missing_receipt_and_invalid_stage_do_not_report_zero_resources() {
        let path = output("missing");
        assert!(report("base", "load", path, true)["cpuSeconds"].is_null());
        let path = output("failed");
        let observer = Bodies::new(std::process::id(), 2);
        observer.complete();
        observer.save(path.clone(), "pressure", false);
        let r = report("head", "pressure", path.clone(), true);
        assert_eq!(r["raw"]["consumed"], 1);
        assert!(r["raw"]["sample"].is_null() && r["peakProcessRssBytes"].is_null());
        observer.complete();
        observer.save(path.clone(), "pressure", false);
        let r = report("head", "pressure", path.clone(), true);
        assert_eq!(r["raw"]["consumed"], 2);
        assert!(r["raw"]["sample"].is_object() && r["cpuSeconds"].is_null());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn early_readiness_exit_keeps_an_invalid_observation() {
        let path = output("early-exit");
        drop(Load::begin(std::process::id(), path.clone()));
        let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["executionValid"], false);
        assert_eq!(raw["sample"]["pid"], std::process::id());
        fs::remove_file(path).unwrap();
    }
}
