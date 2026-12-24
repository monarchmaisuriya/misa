use misa_core::paths;
use serde_json::json;
use sqlx::Row;
use std::path::PathBuf;
use tokio::net::TcpStream;

fn unlock(base_dir: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    return crate::data_unlock::unlock_for_reading(base_dir);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = base_dir;
        Ok(())
    }
}

async fn read_facts_here(db_path: &std::path::Path) -> Result<crate::data_facts::DataFacts, &'static str> {
    let db = misa_db::DatabaseManager::new(&db_path.to_string_lossy(), Default::default())
        .await
        .map_err(|_| "error reading db")?;
    let facts = match db.pool.acquire().await {
        Ok(mut conn) => crate::data_facts::read(&mut conn).await.map_err(|_| "error reading db"),
        Err(_) => Err("error reading db"),
    };
    db.close().await;
    facts
}

pub async fn handle_status_command(
    json: bool,
    data_dir: &Option<String>,
    port: u16,
) -> anyhow::Result<()> {
    let base_dir = get_base_dir(data_dir)?;
    // db.sqlite lives at the top of the misa dir; the `data/` subdir
    // holds the recording media (chunked mp4s), which is what `dir_size`
    // reports below. Previously this joined "data" too, which always read
    // from an empty file and made `status` print 0 frames.
    let db_path = base_dir.join("db.sqlite");

    // Check if server is running
    let running = TcpStream::connect(format!("127.0.0.1:{}", port))
        .await
        .is_ok();

    // Ask the running Misa first: reading the database here needs the
    // data key, and reading the key asks for the login password.
    let facts = match crate::data_facts::from_misa_or_unlock(&base_dir, port, || unlock(&base_dir)).await {
        crate::data_facts::Source::Misa(facts) => Ok(facts),
        crate::data_facts::Source::Here(unlocked) => {
            unlocked?;
            if db_path.exists() { read_facts_here(&db_path).await } else { Err("no data") }
        }
    };
    let (frame_count, audio_count, last_timestamp) = match facts {
        Ok(facts) => (facts.frames, facts.audio_transcriptions, facts.last_frame.unwrap_or_else(|| "never".to_string())),
        Err(reason) => (0, 0, reason.to_string()),
    };

    // Get data dir size
    let data_size = dir_size(&base_dir.join("data")).unwrap_or(0);
    let data_size_human = format_bytes(data_size);

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "running": running,
                "port": port,
                "frames": frame_count,
                "audio_transcriptions": audio_count,
                "last_capture": last_timestamp,
                "data_size_bytes": data_size,
                "data_size": data_size_human,
                "data_dir": base_dir.to_string_lossy(),
            }))?
        );
    } else {
        let status = if running { "running" } else { "not running" };
        let status_icon = if running { "●" } else { "○" };
        println!("misa: {} {} (port {})", status_icon, status, port);
        println!("frames:       {}", frame_count);
        println!("audio:        {}", audio_count);
        println!("last capture: {}", last_timestamp);
        println!("data size:    {}", data_size_human);
        println!("data dir:     {}", base_dir.display());
    }

    Ok(())
}

fn get_base_dir(custom_path: &Option<String>) -> anyhow::Result<PathBuf> {
    Ok(paths::data_dir_from(custom_path.as_deref())?)
}

fn dir_size(path: &PathBuf) -> std::io::Result<u64> {
    let mut size = 0;
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                size += dir_size(&entry.path())?;
            } else {
                size += metadata.len();
            }
        }
    }
    Ok(size)
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}
