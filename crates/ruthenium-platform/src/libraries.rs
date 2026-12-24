//! Where Windows looks for the libraries a program loads.

/// From here on, libraries loaded by name come from Windows's own folder only, not from
/// beside the program: started from the Downloads folder, that is anything a web page left
/// there. (Those the program is linked to are held to the same by `/DEPENDENTLOADFLAG`,
/// in the client's build script.) A library given by its whole path, as graphics drivers
/// and overlays are, still loads. Nothing to do on other systems.
pub fn system_libraries_only() {
    #[cfg(windows)]
    {
        /// `LOAD_LIBRARY_SEARCH_SYSTEM32`.
        const SYSTEM32: u32 = 0x800;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetDefaultDllDirectories(directories: u32) -> i32;
        }
        // SAFETY: takes flags only, and changes only where later loads look.
        if unsafe { SetDefaultDllDirectories(SYSTEM32) } == 0 {
            eprintln!(
                "[platform] SetDefaultDllDirectories: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}
