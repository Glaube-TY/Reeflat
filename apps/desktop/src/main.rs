#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod supervisor;
#[cfg(windows)]
mod system;
#[cfg(windows)]
#[allow(dead_code)]
mod theme;
#[cfg(windows)]
mod updates;
#[cfg(windows)]
mod windows_host;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    windows_host::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The desktop host requires Windows.");
    std::process::exit(1);
}
