use super::AuthCommand;
use anyhow::Result;
use std::path::PathBuf;

pub async fn handle_auth_command(command: &AuthCommand) -> Result<()> {
    match command {
        AuthCommand::Token { data_dir } => {
            println!("{}", token_for_data_dir(data_dir)?);
            Ok(())
        }
    }
}

/// The token of the data directory in use: `--data-dir` when given,
/// otherwise the default (`MISA_DATA_DIR` or `~/.misa`).
fn token_for_data_dir(data_dir: &Option<String>) -> Result<String> {
    let data_dir = data_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(misa_core::paths::default_misa_data_dir);
    crate::api_token::read_token(&data_dir)
}

#[cfg(test)]
mod tests {
    use super::token_for_data_dir;
    use crate::api_token::load_or_create_token;

    #[test]
    fn auth_token_reads_the_given_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let token = load_or_create_token(dir.path()).unwrap();
        let arg = Some(dir.path().to_string_lossy().into_owned());
        assert_eq!(token_for_data_dir(&arg).unwrap(), token);
    }

    #[test]
    fn auth_token_fails_for_a_data_dir_without_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let arg = Some(dir.path().to_string_lossy().into_owned());
        assert!(token_for_data_dir(&arg).is_err());
    }
}
