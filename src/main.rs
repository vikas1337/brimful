//! Brimful: pour files between your PC or Mac and any phone.
//!
//! One program that serves one web page. The computer and every phone open that page, and everything
//! they send each other goes through this program over the local network.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(test)]
mod tests;
mod web;
mod zip;
#[cfg_attr(windows, path = "win.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
mod os;

use std::path::PathBuf;

fn main() {
    // Files come from Explorer's "Send to" menu. `--quiet` comes from starting with the computer.
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let quiet = args.iter().any(|a| a.as_os_str() == "--quiet");
    let files: Vec<PathBuf> = args.iter().filter(|a| a.exists()).filter_map(|a| std::path::absolute(a).ok()).collect();
    if os::hand_over(&files, quiet) {
        return;
    }
    let runtime = tokio::runtime::Runtime::new().expect("the system gave us no threads");
    match runtime.block_on(web::start(os::data_dir())) {
        Ok(app) => {
            if !files.is_empty() {
                app.hold(files);
            }
            os::run(app, quiet);
        }
        Err(_) => os::alert("Brimful could not start, because other programs use all of its network ports (2746 to 2755)."),
    }
    // Don't wait for downloads that are still running.
    std::process::exit(0);
}
