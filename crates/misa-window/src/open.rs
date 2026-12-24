//! Opening things outside the window: links and folders go to macOS, never
//! into the window's own page.

/// True for the links the window hands to macOS. Everything else (files,
/// scripts, other apps' link types) is refused, because note and chat text
/// comes from models and recordings.
pub fn is_safe_link(link: &str) -> bool {
    let link = link.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|start| link.starts_with(start) && link.len() > start.len())
}

/// Opens a safe link in the reader's browser or mail app.
pub fn open_link(link: &str) -> anyhow::Result<()> {
    anyhow::ensure!(is_safe_link(link), "the window opens only https, http and mailto links");
    let status = std::process::Command::new("/usr/bin/open").arg("--").arg(link.trim()).status()?;
    anyhow::ensure!(status.success(), "macOS could not open the link");
    Ok(())
}

/// True for the only address the window's page may load: its own.
pub fn is_own_page(address: &str) -> bool {
    address == "dioxus://index.html" || address.starts_with("dioxus://index.html/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_mail_links_are_opened() {
        for link in ["https://example.com/a", "HTTP://example.com", " mailto:someone@example.com "] {
            assert!(is_safe_link(link), "{link}");
        }
        for link in ["file:///etc/passwd", "javascript:alert(1)", "x-apple.systempreferences:", "https://", "", "/Applications", "data:text/html,hi"] {
            assert!(!is_safe_link(link), "{link}");
            assert!(open_link(link).is_err(), "{link}");
        }
    }

    #[test]
    fn the_page_loads_only_itself() {
        assert!(is_own_page("dioxus://index.html"));
        assert!(is_own_page("dioxus://index.html/"));
        for address in ["https://example.com", "dioxus://index.html.example.com/", "file:///tmp/a.html", "dioxus://other/"] {
            assert!(!is_own_page(address), "{address}");
        }
    }
}
