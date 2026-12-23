//! Reuse unpacked desktop runtimes across switches. The desktop owns the active
//! directory; the switcher owns only its sibling cache and the identity map.
use crate::{
    accounts, config_ops, config_store, diagnostics::log, instance::write_json, server::App,
};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const ACTIVE: &str = "codex-primary-runtime";
const CACHE: &str = ".switcher-cache";
const INDEX: &str = "runtime-cache.json";

fn root() -> io::Result<PathBuf> {
    let home = crate::platform::user_home();
    if !home.is_absolute() {
        return Err(io::Error::other("无法确定运行时缓存的用户目录"));
    }
    Ok(home.join(".cache").join("codex-runtimes"))
}

pub fn identity(app: &App) -> Option<String> {
    let home = app.codex_home();
    let source = config_ops::read(&home.join("config.toml"))
        .ok()?
        .unwrap_or_default();
    let config: toml::Value = toml::from_str(&source).ok()?;
    if config
        .get("model_provider")
        .is_some_and(|v| v.as_str() != Some("openai"))
    {
        return Some("api".into());
    }
    let auth = config_store::read_json(&home.join("auth.json")).ok()?;
    Some(format!(
        "official:{}",
        accounts::identity(&auth)?["id"].as_str()?
    ))
}

fn valid(version: &str) -> bool {
    !version.is_empty()
        && !version.ends_with('.')
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn desktop_running(snapshot: &Value) -> io::Result<bool> {
    // The runtime is shared by all CODEX_HOME directories for this OS user.
    let pids = snapshot["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["kind"] == "desktop")
        .flat_map(|c| [c["pid"].as_u64(), c["desktopPid"].as_u64()])
        .flatten();
    for pid in pids {
        if crate::platform::running(pid as u32)? {
            return Ok(true);
        }
    }
    Ok(false)
}

// Do not follow a symlink or a Windows junction when moving or pruning bundles.
fn directory(path: &Path) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("运行时缓存目录是重解析点"));
        }
    }
    if !meta.is_dir() {
        return Err(io::Error::other("运行时缓存路径不是普通目录"));
    }
    Ok(true)
}

fn prune(cache: &Path, retained: &serde_json::Map<String, Value>, current: &str) -> io::Result<()> {
    let mut referenced = vec![];
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(version) = name.to_str().filter(|v| valid(v)) else {
            continue;
        };
        if !entry.file_type()?.is_dir() || !directory(&entry.path())? {
            continue;
        }
        if retained.values().any(|v| v == version) {
            referenced.push((
                version == current,
                entry.metadata()?.modified()?,
                entry.path(),
            ));
        } else {
            fs::remove_dir_all(entry.path())?;
        }
    }
    // Renaming a bundle does not update its mtime. Keep the just-stashed bundle first.
    referenced.sort_unstable_by(|a, b| b.cmp(a));
    for (_, _, path) in referenced.into_iter().skip(4) {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

pub fn swap(
    app: &App,
    snapshot: &Value,
    previous: Option<&str>,
    next: Option<&str>,
) -> io::Result<Value> {
    let record = |result: Value| -> io::Result<Value> {
        log(&app.bridge, "desktop.runtimeCache", result.clone())?;
        Ok(result)
    };
    if desktop_running(snapshot)? {
        return record(json!({"skipped":"desktop_running"}));
    }
    let root = root()?;
    let active = root.join(ACTIVE);
    if active.join("selected-framework").try_exists()? {
        return record(json!({"skipped":"windows_framework"}));
    }
    let manifest = active.join("runtime.json");
    if !manifest.is_file() || !directory(&active)? {
        return record(json!({"skipped":"no_runtime"}));
    }
    let runtime = config_store::read_json(&manifest)?;
    let Some(version) = runtime["bundleVersion"].as_str().filter(|v| valid(v)) else {
        return record(json!({"skipped":"invalid_version"}));
    };
    let file = app.bridge.join(INDEX);
    let mut index = accounts::read(&file, json!({"identities":{}}))?;
    let identities = index
        .get_mut("identities")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| io::Error::other("运行时缓存映射无效"))?;
    if let Some(key) = previous {
        identities.insert(key.into(), json!(version));
    }
    let target = next.and_then(|k| identities.get(k)).and_then(Value::as_str);
    let cache = root.join(CACHE);
    let result = match target {
        None => json!({"action":"recorded","version":version}),
        Some(v) if v == version => json!({"action":"keep","version":version}),
        Some(v) if !valid(v) => return record(json!({"skipped":"invalid_version"})),
        Some(v) => {
            if !directory(&cache)? {
                fs::create_dir(&cache)?;
            }
            let incoming = cache.join(v);
            let outgoing = cache.join(version);
            let hit = directory(&incoming)? && incoming.join("runtime.json").is_file();
            if hit
                && (incoming.join("selected-framework").try_exists()?
                    || config_store::read_json(&incoming.join("runtime.json"))?["bundleVersion"]
                        != v)
            {
                return record(json!({"skipped":"invalid_version"}));
            }
            if directory(&outgoing)? {
                fs::remove_dir_all(&outgoing)?;
            }
            fs::rename(&active, &outgoing)?;
            if hit {
                if let Err(error) = fs::rename(&incoming, &active) {
                    fs::rename(&outgoing, &active).map_err(|rollback| {
                        io::Error::other(format!("运行时切换失败：{error}，回滚失败：{rollback}"))
                    })?;
                    return Err(error);
                }
                json!({"action":"swapped","from":version,"to":v})
            } else {
                json!({"action":"stashed","version":version,"expected":v})
            }
        }
    };
    write_json(&file, &index)?;
    if matches!(result["action"].as_str(), Some("swapped" | "stashed")) {
        prune(&cache, index["identities"].as_object().unwrap(), version)?;
    }
    record(result)
}

pub fn cleanup(app: &App) -> io::Result<()> {
    let cache = root()?.join(CACHE);
    if directory(&cache)? {
        fs::remove_dir_all(cache)?;
    }
    let file = app.bridge.join(INDEX);
    if file.try_exists()? {
        fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(version: &str) {
        let active = root().unwrap().join(ACTIVE);
        write_json(
            &active.join("runtime.json"),
            &json!({"bundleVersion":version}),
        )
        .unwrap();
        fs::write(active.join("payload"), version).unwrap();
    }

    #[test]
    fn protects_live_desktops_and_windows_frameworks() {
        crate::isolated_app(|app| {
            install("v1");
            let root = root().unwrap();
            let snapshot = json!({"clients":[{"kind":"desktop","home":root.join("other"),
                "desktopPid":std::process::id()}]});
            assert_eq!(
                swap(app, &snapshot, Some("api"), None).unwrap()["skipped"],
                "desktop_running"
            );
            fs::write(root.join(ACTIVE).join("selected-framework"), b"fixture").unwrap();
            assert_eq!(
                swap(app, &json!({}), Some("api"), None).unwrap()["skipped"],
                "windows_framework"
            );
            assert_eq!(
                fs::read_to_string(root.join(ACTIVE).join("payload")).unwrap(),
                "v1"
            );
            assert!(!root.join(CACHE).exists());
            assert!(!app.bridge.join(INDEX).exists());
        });
    }

    #[test]
    fn learns_two_accounts_swaps_both_ways_and_cleans_only_the_cache() {
        crate::isolated_app(|app| {
            let root = root().unwrap();
            let active = root.join(ACTIVE);
            let cache = root.join(CACHE);
            let account = |id: &str| {
                write_json(
                    &app.home.join("auth.json"),
                    &json!({"tokens":{"account_id":id,"access_token":"fixture"}}),
                )
                .unwrap();
                identity(app).unwrap()
            };
            let a = account("A");
            let b = account("B");
            assert!(a.starts_with("official:") && a != b);
            let switch = |from: &str, to: &str| {
                swap(app, &json!({"clients":[]}), Some(from), Some(to)).unwrap()
            };
            install("v1");
            assert_eq!(switch(&a, &b)["action"], "recorded");
            assert_eq!(fs::read_to_string(active.join("payload")).unwrap(), "v1");
            install("v2");
            assert_eq!(switch(&b, &a)["action"], "stashed");
            assert!(!active.exists());
            assert_eq!(fs::read_to_string(cache.join("v2/payload")).unwrap(), "v2");
            install("v1");
            for (from, to, old, new) in [(&a, &b, "v1", "v2"), (&b, &a, "v2", "v1")] {
                assert_eq!(
                    switch(from, to),
                    json!({"action":"swapped","from":old,"to":new})
                );
                assert_eq!(fs::read_to_string(active.join("payload")).unwrap(), new);
                assert_eq!(
                    fs::read_to_string(cache.join(old).join("payload")).unwrap(),
                    old
                );
                assert!(!cache.join(new).exists());
            }
            assert_eq!(switch(&a, &a)["action"], "keep");
            cleanup(app).unwrap();
            assert!(!cache.exists() && !app.bridge.join(INDEX).exists());
            assert_eq!(fs::read_to_string(active.join("payload")).unwrap(), "v1");
        });
    }
}
