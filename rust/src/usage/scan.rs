//! Incremental extraction; serde ignores conversation fields instead of materializing them.
use super::{Source, text};
use crate::{server::App, sqlite::Database};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Default, Deserialize)]
struct Envelope {
    #[serde(default)]
    timestamp: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    payload: Payload,
    #[serde(default)]
    message: Message,
    #[serde(default)]
    cwd: String,
    #[serde(default, rename = "isApiErrorMessage")]
    api_error: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default, rename = "apiErrorStatus")]
    error_status: Option<u16>,
}
#[derive(Default, Deserialize)]
struct Message {
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    usage: Value,
}
#[derive(Default, Deserialize)]
struct Payload {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    response_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    service_tier: Option<String>,
    #[serde(default)]
    thread_settings: Value,
    #[serde(default)]
    info: Value,
    #[serde(default)]
    usage: Value,
    #[serde(default)]
    error: Value,
    #[serde(default)]
    role: String,
}
#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    tail: Option<String>,
    #[serde(default)]
    modern: bool,
    #[serde(default)]
    total: Value,
    #[serde(default)]
    thread: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    last: Option<i64>,
    #[serde(default)]
    user: Option<i64>,
}
pub fn millis(t: &str) -> Option<i64> {
    time::OffsetDateTime::parse(t, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|v| (v.unix_timestamp_nanos() / 1_000_000) as i64)
}
fn count(v: &Value, name: &str) -> i64 {
    v[name].as_i64().unwrap_or(0).max(0)
}
fn walk(root: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk(&path, files)?;
        } else if path.extension().is_some_and(|v| v == "jsonl")
            || path.to_string_lossy().ends_with(".jsonl.zst")
        {
            files.push(path);
        }
    }
    Ok(())
}
pub fn database(bridge: &Path) -> io::Result<Database> {
    let dir = bridge.join("usage");
    fs::create_dir_all(&dir)?;
    let db = Database::writable(&dir.join("usage.sqlite"))?;
    db.query("CREATE TABLE IF NOT EXISTS files(path TEXT PRIMARY KEY,size INTEGER,mtime TEXT,offset INTEGER,state TEXT)",&[])?;
    db.query("CREATE TABLE IF NOT EXISTS requests(client TEXT,t INTEGER,source_key TEXT,model TEXT,effort TEXT,tier TEXT,input INTEGER,cached_input INTEGER,cache_write_5m INTEGER,cache_write_1h INTEGER,output INTEGER,reasoning INTEGER,ok INTEGER,error TEXT,duration_ms INTEGER,project TEXT,file TEXT,uid TEXT,UNIQUE(client,uid))",&[])?;
    db.query(
        "CREATE INDEX IF NOT EXISTS requests_time ON requests(t)",
        &[],
    )?;
    // Version 2 adds the rows read from Codex's own log database (retries, HTTP failures, background calls).
    if db.query("PRAGMA user_version", &[])?[0]["user_version"].as_i64() < Some(2) {
        db.query(
            "ALTER TABLE requests ADD COLUMN kind TEXT NOT NULL DEFAULT 'turn'",
            &[],
        )?;
        db.query("ALTER TABLE requests ADD COLUMN attempt TEXT", &[])?;
        db.query("PRAGMA user_version=2", &[])?;
    }
    db.query(
        "CREATE TABLE IF NOT EXISTS logs(path TEXT PRIMARY KEY,last INTEGER)",
        &[],
    )?;
    Ok(db)
}
fn insert(
    context: (&Database, &[Source], &str, &str),
    uid: &str,
    e: &Envelope,
    state: &mut State,
    usage: &Value,
    outcome: (bool, Option<String>),
) -> io::Result<()> {
    let (db, sources, client, file) = context;
    let (ok, error) = outcome;
    let Some(t) = millis(&e.timestamp) else {
        return Ok(());
    };
    let source = sources
        .iter()
        .rev()
        .find(|s| s.client == client && s.time() <= t)
        .map(Source::key)
        .unwrap_or_else(|| "untracked".into());
    let previous = if client == "claude" {
        state.user
    } else {
        state.last
    };
    let duration = previous.map(|p| t.saturating_sub(p).max(0));
    let cached = if client == "codex" {
        count(usage, "cached_input_tokens")
    } else {
        count(usage, "cache_read_input_tokens")
    };
    let write5 = if client == "codex" {
        count(usage, "cache_write_input_tokens")
    } else {
        count(&usage["cache_creation"], "ephemeral_5m_input_tokens")
    };
    let write1 = if client == "claude" {
        count(&usage["cache_creation"], "ephemeral_1h_input_tokens")
    } else {
        0
    };
    db.query(
        "INSERT OR IGNORE INTO requests(client,t,source_key,model,effort,tier,input,cached_input,cache_write_5m,cache_write_1h,output,reasoning,ok,error,duration_ms,project,file,uid) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        &[
            json!(client),
            json!(t),
            json!(source),
            if client == "claude" && !ok {
                Value::Null
            } else {
                json!(state.model)
            },
            json!(state.effort.clone().unwrap_or_default()),
            json!(state.tier.clone().unwrap_or_default()),
            json!(count(usage, "input_tokens")),
            json!(cached),
            json!(write5),
            json!(write1),
            json!(count(usage, "output_tokens")),
            json!(if client == "codex" {
                count(usage, "reasoning_output_tokens")
            } else {
                0
            }),
            json!(i64::from(ok)),
            json!(
                error
                    .unwrap_or_default()
                    .chars()
                    .take(120)
                    .collect::<String>()
            ),
            json!(duration.unwrap_or(-1)),
            json!(state.project),
            json!(file),
            json!(uid),
        ],
    )?;
    state.last = Some(t);
    Ok(())
}
fn process(
    db: &Database,
    sources: &[Source],
    client: &str,
    file: &str,
    offset: u64,
    e: Envelope,
    state: &mut State,
) -> io::Result<()> {
    let p = &e.payload;
    if client == "claude" {
        if e.kind == "user" {
            state.user = millis(&e.timestamp);
            return Ok(());
        }
        if e.kind != "assistant" {
            return Ok(());
        }
        state.project = e.cwd.clone();
        state.model = if e.api_error {
            String::new()
        } else {
            e.message.model.clone()
        };
        let uid = if e.message.id.is_empty() {
            format!("{file}:{offset}")
        } else {
            e.message.id.clone()
        };
        let reason = e
            .error
            .clone()
            .or(e.error_status.map(|v| format!("HTTP {v}")));
        insert(
            (db, sources, client, file),
            &uid,
            &e,
            state,
            &e.message.usage,
            (!e.api_error, reason),
        )?;
        return Ok(());
    }
    match e.kind.as_str() {
        "session_meta" => {
            state.thread = p.id.clone();
            state.project = p.cwd.clone();
        }
        "turn_context" => {
            state.model = p.model.clone();
            state.effort = p.effort.clone().or(p.reasoning_effort.clone());
            state.tier = p.service_tier.clone();
        }
        "response_item" if p.role == "user" => state.last = millis(&e.timestamp),
        "token_usage_record" => {
            if !state.modern {
                db.query("DELETE FROM requests WHERE file=?", &[json!(file)])?;
                state.modern = true;
            }
            let thread = if p.thread_id.is_empty() {
                &state.thread
            } else {
                &p.thread_id
            };
            let uid = format!("{thread}:{}", p.response_id);
            insert(
                (db, sources, client, file),
                &uid,
                &e,
                state,
                &p.usage,
                (true, None),
            )?;
        }
        "event_msg" => match p.kind.as_str() {
            "user_message" => state.last = millis(&e.timestamp),
            "thread_settings_applied" => {
                let s = &p.thread_settings;
                if let Some(m) = s["model"].as_str() {
                    state.model = m.into();
                }
                if let Some(v) = s["reasoning_effort"].as_str() {
                    state.effort = Some(v.into());
                }
                if s.get("service_tier").is_some() {
                    state.tier = s["service_tier"].as_str().map(str::to_owned);
                }
            }
            "token_count" if !state.modern && !p.info.is_null() => {
                let total = &p.info["total_token_usage"];
                if count(total, "total_tokens") > count(&state.total, "total_tokens") {
                    let mut delta = json!({});
                    for key in [
                        "input_tokens",
                        "cached_input_tokens",
                        "cache_write_input_tokens",
                        "output_tokens",
                        "reasoning_output_tokens",
                    ] {
                        delta[key] = json!((count(total, key) - count(&state.total, key)).max(0));
                    }
                    let uid = format!("{}:legacy:{offset}", state.thread);
                    insert(
                        (db, sources, client, file),
                        &uid,
                        &e,
                        state,
                        &delta,
                        (true, None),
                    )?;
                }
                state.total = total.clone();
            }
            "task_complete" if !p.error.is_null() => {
                let reason = if let Some(v) = p.error.as_str() {
                    v.to_owned()
                } else {
                    format!(
                        "{}: {}",
                        p.error["codex_error_info"]
                            .as_str()
                            .or(p.error["type"].as_str())
                            .unwrap_or("unknown"),
                        text(&p.error["message"])
                    )
                };
                let uid = format!("{}:error:{}", state.thread, e.timestamp);
                insert(
                    (db, sources, client, file),
                    &uid,
                    &e,
                    state,
                    &json!({}),
                    (false, Some(reason)),
                )?;
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}
// Check the last complete record, never store raw conversation bytes in the index.
fn anchor(input: &mut fs::File, position: u64) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let start = position.saturating_sub(64);
    let mut bytes = [0; 64];
    let tail = &mut bytes[..(position - start) as usize];
    input.seek(SeekFrom::Start(start))?;
    input.read_exact(tail)?;
    Ok(format!("{:x}", Sha256::digest(tail)))
}

pub fn scan(app: &App, db: &Database, sources: &[Source], client: &str) -> io::Result<()> {
    let mut files = vec![];
    if client == "codex" {
        for dir in ["sessions", "archived_sessions"] {
            walk(&app.codex_home().join(dir), &mut files)?;
        }
    } else {
        walk(&super::claude_home().join("projects"), &mut files)?;
    }
    files.sort();
    let mut logical = HashSet::new();
    db.query("BEGIN IMMEDIATE", &[])?;
    let result = (|| {
        for file in files {
            let physical = crate::platform::display_path(&file);
            let compressed = physical.ends_with(".zst");
            let key = physical
                .strip_suffix(".zst")
                .unwrap_or(&physical)
                .to_owned();
            if !logical.insert(key.clone()) {
                continue;
            }
            let meta = fs::metadata(&file)?;
            let size = meta.len();
            let mtime = format!(
                "{}:{}:{}",
                physical,
                meta.modified()?
                    .duration_since(UNIX_EPOCH)
                    .map_err(io::Error::other)?
                    .as_nanos(),
                identity(&meta)
            );
            let old = db
                .query("SELECT * FROM files WHERE path=?", &[json!(key)])?
                .pop();
            if old
                .as_ref()
                .is_some_and(|v| v["size"] == size && v["mtime"] == mtime)
            {
                continue;
            }
            let mut input = fs::File::open(&file)?;
            let mut offset = 0;
            let mut state = State::default();
            if let Some(old) = old
                && !compressed
                && old["size"].as_u64().is_some_and(|n| n < size)
                && text(&old["mtime"]).rsplit(':').next() == mtime.rsplit(':').next()
                && let Some(end) = old["offset"].as_u64().filter(|n| *n > 0)
            {
                let saved: State =
                    serde_json::from_str(text(&old["state"])).map_err(io::Error::other)?;
                // In-place rewrites can preserve the inode or NTFS creation time.
                let matches = if let Some(tail) = &saved.tail {
                    anchor(&mut input, end)? == *tail
                } else {
                    let mut last = [0];
                    input.seek(SeekFrom::Start(end - 1))?;
                    input.read_exact(&mut last)?;
                    last[0] == b'\n'
                };
                if matches {
                    offset = end;
                    state = saved;
                }
            }
            let mut line = vec![];
            let position = 'scan: loop {
                if offset == 0 {
                    db.query("DELETE FROM requests WHERE file=?", &[json!(key)])?;
                    state = State::default();
                }
                input.seek(SeekFrom::Start(offset))?;
                let mut reader: Box<dyn BufRead + '_> = if compressed {
                    Box::new(BufReader::new(
                        ruzstd::decoding::StreamingDecoder::new(&mut input)
                            .map_err(io::Error::other)?,
                    ))
                } else {
                    Box::new(BufReader::new(&mut input))
                };
                let mut position = offset;
                loop {
                    line.clear();
                    let read = reader.read_until(b'\n', &mut line)?;
                    if !line.ends_with(b"\n") {
                        break 'scan position;
                    }
                    let event = match serde_json::from_slice(&line) {
                        Ok(event) => event,
                        Err(_) if offset > 0 && state.tail.is_none() => {
                            // A legacy cursor has no anchor. Discard partial inserts and retry once.
                            offset = 0;
                            continue 'scan;
                        }
                        Err(error) => return Err(io::Error::other(error)),
                    };
                    process(db, sources, client, &key, position, event, &mut state)?;
                    position += read as u64;
                }
            };
            if !compressed && position > 0 {
                state.tail = Some(anchor(&mut input, position)?);
            }
            db.query(
                "INSERT OR REPLACE INTO files VALUES(?,?,?,?,?)",
                &[
                    json!(key),
                    json!(size),
                    json!(mtime),
                    json!(position),
                    json!(serde_json::to_string(&state).map_err(io::Error::other)?),
                ],
            )?;
        }
        if client == "codex" {
            super::logs::scan(&app.codex_home(), db, sources)?;
        }
        Ok::<_, io::Error>(())
    })();
    if result.is_ok() {
        db.query("COMMIT", &[])?;
    } else {
        db.query("ROLLBACK", &[])?;
    }
    result
}
#[cfg(windows)]
fn identity(m: &fs::Metadata) -> u64 {
    use std::os::windows::fs::MetadataExt;
    m.creation_time()
}
#[cfg(unix)]
fn identity(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.ino()
}

#[test]
fn rescans_rewritten_rollout_with_and_without_anchor() {
    use std::io::Write;
    crate::isolated_app(|app| {
        let db = database(&app.bridge).unwrap();
        let dir = app.codex_home().join("sessions");
        fs::create_dir_all(&dir).unwrap();
        let mut file = fs::File::create(dir.join("rollout.jsonl")).unwrap();
        let row = |id: &str| {
            format!(
                "{}\n",
                json!({"timestamp":"2026-11-23T01:00:00Z","type":"token_usage_record",
                "payload":{"thread_id":"t","response_id":id}})
            )
        };
        let mut rewrite = |contents: String, expected: &[&str]| {
            file.rewind().unwrap();
            file.write_all(contents.as_bytes()).unwrap();
            scan(app, &db, &[], "codex").unwrap();
            let rows = db
                .query("SELECT uid FROM requests ORDER BY uid", &[])
                .unwrap();
            assert_eq!(
                rows.iter().map(|r| text(&r["uid"])).collect::<Vec<_>>(),
                expected
            );
        };
        rewrite(row("a"), &["t:a"]);
        let state = || {
            let rows = db.query("SELECT state FROM files", &[]).unwrap();
            serde_json::from_str::<Value>(text(&rows[0]["state"])).unwrap()
        };
        assert!(state()["tail"].is_string());
        // The old offset is still a line boundary, but the first record changed.
        rewrite(row("b") + &row("c"), &["t:b", "t:c"]);
        let mut legacy = state();
        legacy.as_object_mut().unwrap().remove("tail");
        db.query("UPDATE files SET state=?", &[json!(legacy.to_string())])
            .unwrap();
        // With a legacy state the cursor now lands inside the second record.
        rewrite(
            row("longer") + &row("d") + &row("e"),
            &["t:d", "t:e", "t:longer"],
        );
        assert!(state()["tail"].is_string());
    });
}
