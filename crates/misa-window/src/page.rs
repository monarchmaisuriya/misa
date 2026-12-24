//! What every window's page starts with: the compiled styles, the bundled
//! fonts, and the script that follows the Mac's light or dark setting.

use base64::Engine;

/// Tailwind's output for the classes in `src`, built by `styles/build.sh`.
pub const CSS: &str = include_str!("../assets/tailwind.css");

const FONTS: [(&str, u16, &[u8]); 6] = [
    ("Geist", 400, include_bytes!("../fonts/Geist-Regular.otf")),
    ("Geist", 500, include_bytes!("../fonts/Geist-Medium.otf")),
    ("Geist", 600, include_bytes!("../fonts/Geist-SemiBold.otf")),
    ("Geist Mono", 400, include_bytes!("../fonts/GeistMono-Regular.otf")),
    ("Geist Mono", 500, include_bytes!("../fonts/GeistMono-Medium.otf")),
    ("Geist Mono", 600, include_bytes!("../fonts/GeistMono-SemiBold.otf")),
];

/// The page reads nothing from the network: only itself, pictures the window
/// serves from memory, and the local socket Dioxus draws through.
const CONTENT_RULES: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
script-src 'unsafe-inline' 'unsafe-eval' dioxus:; style-src 'unsafe-inline'; img-src dioxus: data:; \
font-src data:; connect-src dioxus: ws://127.0.0.1:*; media-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'\">";

/// Adds or removes the `dark` class as the Mac's setting changes.
const FOLLOW_SYSTEM: &str = "<script>(function(){var m=window.matchMedia('(prefers-color-scheme: dark)');\
function a(){document.documentElement.classList.toggle('dark',m.matches)}a();m.addEventListener('change',a)})()</script>";

/// The text put inside the page's `<head>`.
pub fn head() -> String {
    let mut fonts = String::new();
    for (family, weight, bytes) in FONTS {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        fonts.push_str(&format!(
            "@font-face{{font-family:\"{family}\";font-weight:{weight};font-style:normal;src:url(data:font/otf;base64,{data}) format(\"opentype\")}}"
        ));
    }
    format!("{CONTENT_RULES}<style>{fonts}</style><style>{CSS}</style>{FOLLOW_SYSTEM}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    fn crate_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn source_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                source_files(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    /// The part of the compiled CSS for one selector, such as `:root`.
    fn block(selector: &str) -> &'static str {
        let start = CSS.find(&format!("{selector}{{")).unwrap_or_else(|| panic!("no {selector} block")) + selector.len() + 1;
        &CSS[start..start + CSS[start..].find('}').unwrap()]
    }

    #[test]
    fn the_theme_is_shadcns_default_light_and_dark() {
        // shadcn/ui's default (neutral) theme, as Tailwind writes it.
        let light = [
            "--radius:.625rem",
            "--background:oklch(100% 0 0)",
            "--foreground:oklch(14.5% 0 0)",
            "--primary:oklch(20.5% 0 0)",
            "--primary-foreground:oklch(98.5% 0 0)",
            "--muted:oklch(97% 0 0)",
            "--muted-foreground:oklch(55.6% 0 0)",
            "--destructive:oklch(57.7% .245 27.325)",
            "--border:oklch(92.2% 0 0)",
            "--ring:oklch(70.8% 0 0)",
            "--sidebar:oklch(98.5% 0 0)",
        ];
        let dark = [
            "--background:oklch(14.5% 0 0)",
            "--foreground:oklch(98.5% 0 0)",
            "--primary:oklch(92.2% 0 0)",
            "--primary-foreground:oklch(20.5% 0 0)",
            "--muted:oklch(26.9% 0 0)",
            "--border:oklch(100% 0 0/.1)",
            "--sidebar:oklch(20.5% 0 0)",
        ];
        for token in light {
            assert!(block(":root").contains(token), "light theme lacks {token}");
        }
        for token in dark {
            assert!(block(".dark").contains(token), "dark theme lacks {token}");
        }
    }

    #[test]
    fn the_css_is_built_from_these_inputs() {
        let dir = crate_dir();
        let mut sources = Vec::new();
        source_files(&dir.join("src"), &mut sources);
        // The same order as `find src -name '*.rs' | LC_ALL=C sort`.
        sources.sort_by(|a, b| a.as_os_str().as_encoded_bytes().cmp(b.as_os_str().as_encoded_bytes()));
        let mut hash = Sha256::new();
        for path in [dir.join("styles/input.css"), dir.join("styles/package-lock.json")].iter().chain(&sources) {
            hash.update(std::fs::read(path).unwrap());
        }
        let now: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        let built = std::fs::read_to_string(dir.join("assets/tailwind.hash")).unwrap();
        assert_eq!(built.trim(), now, "the sources changed after assets/tailwind.css was built; run `sh styles/build.sh`");
    }

    #[test]
    fn no_page_puts_raw_html_into_the_window() {
        let mut sources = Vec::new();
        source_files(&crate_dir().join("src"), &mut sources);
        let word = ["dangerous", "inner", "html"].join("_");
        for path in sources {
            assert!(!std::fs::read_to_string(&path).unwrap().contains(&word), "{} uses {word}", path.display());
        }
    }

    #[test]
    fn the_head_carries_the_styles_the_fonts_and_the_content_rules() {
        let head = head();
        assert!(head.starts_with("<meta http-equiv=\"Content-Security-Policy\""));
        assert_eq!(head.matches("@font-face").count(), 6);
        assert!(head.contains("--background:oklch(100% 0 0)"));
        for loads in ["url(http", "url(\"http", "url('http", "@import", "src=\"http", "href=\"http"] {
            assert!(!head.contains(loads), "the page must load nothing from the network, found {loads}");
        }
    }
}
