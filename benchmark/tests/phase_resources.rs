//! Linux kernel interface checks only. No graph workload or timing comparison.
#[cfg(target_os = "linux")]
#[test]
fn peak_reset_reports_the_second_window() {
    use std::{fs, process::Command};
    if std::env::var_os("GRAPHITE_TEST_PHASE_CHILD").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "peak_reset_reports_the_second_window"])
            .env("GRAPHITE_TEST_PHASE_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let peak = || {
        fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("VmHWM:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let len = 48 * 1024 * 1024;
    // Explicit faults and munmap avoid a malloc implementation retaining the mapping.
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
            -1,
            0,
        );
        assert_ne!(ptr, libc::MAP_FAILED);
        for i in (0..len).step_by(4096) {
            ptr.cast::<u8>().add(i).write_volatile(1);
        }
        assert_eq!(libc::munmap(ptr, len), 0);
    }
    let high = peak();
    fs::write("/proc/self/clear_refs", "5").unwrap();
    assert!(peak() + 16 * 1024 < high);
}
