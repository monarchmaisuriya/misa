//! How the window reaches the running Misa: its port, its token files and one
//! HTTP client setup.

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;

/// The port Misa's local API listens on.
pub fn port(data_dir: &Path) -> Result<u16> {
    Ok(misa_config::load_user_config(data_dir)
        .map_err(anyhow::Error::msg)?
        .api_port
        .unwrap_or(misa_config::DEFAULT_API_PORT))
}

/// The token in `data_dir/<file>`, or `None` while Misa has not written it yet.
pub fn token(data_dir: &Path, file: &str) -> Result<Option<String>> {
    match std::fs::read_to_string(data_dir.join(file)) {
        Ok(token) => Ok(Some(token.trim().to_string())),
        // Misa writes it when it first starts.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read Misa's {file}")),
    }
}

pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(3)).timeout(timeout).build()?)
}
