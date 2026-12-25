//! The processor's name, for the debug screen.

/// What the processor calls itself (`AMD Ryzen AI 9 HX 370 w/ Radeon 890M`); `None` where
/// it does not say. Asks anew at each call.
pub fn cpu_name() -> Option<String> {
    let name = name()?;
    // (The names are padded, inside too.)
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// The brand string, 48 bytes in three leaves of `cpuid`.
#[cfg(target_arch = "x86_64")]
fn name() -> Option<String> {
    use std::arch::x86_64::__cpuid;
    const FIRST: u32 = 0x8000_0002;
    const LAST: u32 = 0x8000_0004;
    if __cpuid(0x8000_0000).eax < LAST {
        return None;
    }
    let bytes: Vec<u8> = (FIRST..=LAST)
        .map(__cpuid)
        .flat_map(|r| [r.eax, r.ebx, r.ecx, r.edx])
        .flat_map(u32::to_le_bytes)
        .take_while(|b| *b != 0)
        .collect();
    String::from_utf8(bytes).ok()
}

#[cfg(all(target_os = "macos", not(target_arch = "x86_64")))]
fn name() -> Option<String> {
    let mut out = [0u8; 128];
    let mut len = out.len();
    // SAFETY: the name is a C string, and the system writes at most `len` bytes to `out`.
    let failed = unsafe {
        libc::sysctlbyname(
            c"machdep.cpu.brand_string".as_ptr(),
            out.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if failed != 0 {
        return None;
    }
    let end = out.iter().position(|b| *b == 0)?;
    String::from_utf8(out[..end].to_vec()).ok()
}

#[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
fn name() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("model name")?.split_once(':'))
        .map(|(_, name)| name.to_owned())
}

#[cfg(not(any(target_arch = "x86_64", target_os = "macos", target_os = "linux")))]
fn name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_name_is_tidy() {
        if let Some(name) = super::cpu_name() {
            assert!(!name.contains("  ") && !name.contains('\0'), "{name:?}");
        }
    }
}
