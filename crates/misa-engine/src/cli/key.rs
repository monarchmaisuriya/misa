//! `misa key ...`: shows the recovery code, and puts it back in the login
//! keychain. The confirmation prompt runs before either is reached.

use std::io::BufRead;
use std::path::Path;

use anyhow::{bail, Result};

use super::KeyCommand;

pub async fn handle_key_command(command: &KeyCommand, data_dir: &Path) -> Result<()> {
    match command {
        KeyCommand::RecoveryCode => show_recovery_code(),
        KeyCommand::Restore => restore_from_input(data_dir).await,
    }
}

#[cfg(target_os = "macos")]
fn keychain() -> Result<misa_secrets::data_key::LoginKeychain> {
    Ok(misa_secrets::data_key::LoginKeychain::for_this_app()?)
}

#[cfg(target_os = "macos")]
fn show_recovery_code() -> Result<()> {
    let Some(key) = misa_secrets::data_key::load(&keychain()?)? else {
        bail!("Misa has no data key yet; one is made the first time Misa records");
    };
    println!("{}", misa_secrets::data_key::recovery_code(&key));
    eprintln!("Keep this code somewhere safe and private. Anyone with it and your files can read your recordings.");
    Ok(())
}

#[cfg(target_os = "macos")]
async fn restore_from_input(data_dir: &Path) -> Result<()> {
    eprint!("Recovery code: ");
    let line = read_line_without_echo()?;
    eprintln!();
    let Some(key) = misa_secrets::data_key::parse_recovery_code(&line) else {
        bail!("that is not a recovery code: it needs 64 letters and digits (0-9, a-f), dashes optional");
    };
    let opens = crate::data_unlock::key_opens_data(data_dir, &key).await;
    match misa_secrets::data_key::restore(&keychain()?, &key, |_| opens)? {
        misa_secrets::data_key::Restored::Stored => println!("  ✓ data key restored to the login keychain"),
        misa_secrets::data_key::Restored::AlreadyThere => println!("  the login keychain already holds this key"),
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn show_recovery_code() -> Result<()> {
    bail!("Misa encrypts its data only on macOS")
}

#[cfg(not(target_os = "macos"))]
async fn restore_from_input(_data_dir: &Path) -> Result<()> {
    bail!("Misa encrypts its data only on macOS")
}

/// Reads one line from standard input. When it is a terminal, typing is not
/// shown, so the code does not stay on screen or in the scrollback.
fn read_line_without_echo() -> Result<String> {
    let fd = libc::STDIN_FILENO;
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let is_terminal = unsafe { libc::isatty(fd) } == 1 && unsafe { libc::tcgetattr(fd, &mut saved) } == 0;
    if is_terminal {
        let mut quiet = saved;
        quiet.c_lflag &= !libc::ECHO;
        quiet.c_lflag |= libc::ECHONL;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) };
    }
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    if is_terminal {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &saved) };
    }
    read?;
    Ok(line)
}
