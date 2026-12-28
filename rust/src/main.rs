//! Screenshot-free desktop control MCP server for KDE Plasma (Wayland),
//! Hyprland and Windows.
//!
//! Same tools and output as the former Python server (server.py, removed
//! after 4cd2632), plus `batch`.
//! Every app-scoped operation is restricted to the allowlist (re-read on
//! every call). Platform code lives behind the `Backend` trait.

mod backend;
mod delivery;
mod doctor;
mod flow;
mod launch_pick;
#[cfg(target_os = "linux")]
mod linux;
mod policy;
mod render;
mod schemas;
mod selfguard;
mod semantic;
mod server;
mod shot;
mod spill;
mod takeover;
mod trace;
mod update;
#[cfg(windows)]
mod windows;
// The Windows backend's pure helpers, so their tests also run on Linux.
#[cfg(all(test, not(windows)))]
#[path = "windows/logic/mod.rs"]
#[allow(dead_code, unused_imports)]
mod windows_logic;

use server::protocol::serve;

#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("desktop-mcp supports Linux (KDE Plasma, Hyprland) and Windows only");

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("desktop-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("--indicator") {
        if let Err(e) = linux::indicator::run() {
            eprintln!("desktop-mcp indicator: {e}");
            std::process::exit(1);
        }
        return;
    }
    // Tool calls run as local tasks: the backends are not `Send`.
    let local = tokio::task::LocalSet::new();
    #[cfg(target_os = "linux")]
    let result = local
        .run_until(async {
            match linux::LinuxBackend::new().await {
                Ok(b) => serve(b).await,
                Err(e) => Err(e),
            }
        })
        .await;
    #[cfg(windows)]
    let result = local
        .run_until(async {
            match windows::WindowsBackend::new() {
                Ok(b) => serve(b).await,
                Err(e) => Err(e),
            }
        })
        .await;
    if let Err(e) = result {
        eprintln!("desktop-mcp: {e}");
        std::process::exit(1);
    }
    // Exit now: after a signal, tokio's stdin reader is still blocked in a
    // read on a pipe the client keeps open, and dropping the runtime would
    // wait for it forever.
    std::process::exit(0);
}
