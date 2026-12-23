#![cfg_attr(windows, windows_subsystem = "windows")]

mod accounts;
mod adapter;
mod adapter_convert;
mod claude;
mod config;
mod config_catalog;
mod config_network;
mod config_ops;
mod config_store;
mod config_text;
mod diagnostics;
mod desktop_runtime;
mod desktop_sidebar;
mod editor_integration;
mod editors;
mod instance;
mod integration;
mod lifecycle;
mod mcp;
mod migration;
mod official_session;
mod packaging;
mod platform;
mod remote;
mod server;
mod sqlite;
mod switching;
mod thread_routing;
mod update;
mod usage;

// Give tests that use the OS home directory their own process instead of changing
// environment variables underneath other tests running in parallel.
#[cfg(test)]
fn isolated_app(test: impl FnOnce(&server::App)) {
    use std::{env, fs, process::Command};
    if let Some(root) = env::var_os("SWITCHER_UNIT_ROOT") {
        let root = std::path::PathBuf::from(root);
        assert_eq!(platform::user_home(), root);
        let app = instance::fixture_app().unwrap();
        assert_eq!(app.bridge, root.join("bridge"));
        assert_eq!(app.codex_home(), root.join("codex"));
        test(&app);
        return;
    }
    let root = env::temp_dir().join(format!("switcher-test-{}", editors::uuid().unwrap()));
    fs::create_dir_all(root.join("codex")).unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
        .env("SWITCHER_UNIT_ROOT", &root)
        .env("USERPROFILE", &root)
        .env("HOME", &root)
        .env("BRIDGE_HOME", root.join("bridge"))
        .env("BRIDGE_CODEX_HOME", root.join("codex"))
        .env("CODEX_HOME", root.join("codex"))
        .output();
    let ran = root.join("bridge").is_dir();
    fs::remove_dir_all(root).unwrap();
    let output = result.unwrap();
    assert!(ran && output.status.success(), "{output:?}");
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    if matches!(std::env::args().nth(1).as_deref(), Some("--cli" | "--mcp")) {
        platform::attach_parent_console();
    }
    if std::env::args().nth(1).as_deref() == Some("--stop-installed") {
        let record = std::env::args().nth(2).ok_or("Running record required")?;
        let target = std::env::args()
            .nth(3)
            .ok_or("Installed directory required")?;
        instance::stop_installed(std::path::Path::new(&record), std::path::Path::new(&target))
            .await?;
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        return mcp::run().await;
    }
    if std::env::args().nth(1).as_deref() == Some("--update-worker") {
        let path = std::env::args().nth(2).ok_or("Update job path required")?;
        update::worker(std::path::Path::new(&path)).await?;
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--build-info") {
        let mut build = instance::runtime();
        for field in ["pid", "entry", "runtime"] {
            build.as_object_mut().unwrap().remove(field);
        }
        println!("{build}");
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--cli") {
        let app = instance::fixture_app()?;
        let action = std::env::args().nth(2).unwrap_or_default();
        if !["status", "restore", "cleanup"].contains(&action.as_str()) {
            println!("usage: codex-switcher --cli status|restore|cleanup");
            std::process::exit(2);
        }
        match lifecycle::cli(&app, &action).await {
            Ok(output) => println!("{output}"),
            Err(error) => {
                eprintln!("ERROR: {error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    instance::run().await
}
