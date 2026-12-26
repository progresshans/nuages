//! Linux keeps the high-water mark for the current address space in procfs.
//! Reading it in the test process excludes Python and Cargo before exec.
pub fn report() -> std::io::Result<()> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let bytes = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|s| s.trim().strip_suffix(" kB"))
        .and_then(|s| s.trim().parse::<u64>().ok())
        .and_then(|kib| kib.checked_mul(1024))
        .filter(|&value| value > 0)
        .ok_or_else(|| std::io::Error::other("missing Linux reader VmHWM"))?;
    println!("NUAGES_BULK peak_rss_bytes={bytes}");
    Ok(())
}
