//! What every window's page starts with: the compiled styles, the bundled
//! fonts, and the script that applies the window's appearance settings.

use crate::window_prefs::WindowPrefs;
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

// Only a newly mounted review or recovery action takes focus. When it
// disappears, leave focus alone if the user already moved elsewhere.
const REVIEW_FOCUS: &str = r#"
(() => {
    const selector = '[data-misa-review],[data-misa-focus]';
    let current;
    const visible = el => el && el.isConnected && el.getClientRects().length &&
        !el.closest('[inert]') && getComputedStyle(el).visibility === 'visible';
    new MutationObserver(records => {
        for (const record of records) {
            for (const node of record.addedNodes) {
                if (node.nodeType !== 1 || !node.isConnected) continue;
                const groups = node.matches(selector) ? [node] : node.querySelectorAll(selector);
                for (const group of groups) {
                    if (!visible(group)) continue;
                    const button = [...group.querySelectorAll('button:enabled')].find(visible);
                    if (!button) continue;
                    current = {group, origin: document.activeElement};
                    button.focus();
                    return;
                }
            }
        }
        if (!current || current.group.isConnected) return;
        const {group, origin} = current;
        current = null;
        if (document.activeElement !== document.body) return;
        const id = group.dataset.misaReview || group.dataset.misaFocus;
        const target = id ? document.getElementById(id) : origin;
        if (visible(target) && !target.matches(':disabled') && target !== document.body) target.focus();
        if (document.activeElement === document.body) {
            [...document.querySelectorAll('h1[tabindex="-1"]')].find(visible)?.focus();
        }
    }).observe(document, {childList:true, subtree:true});
    window.addEventListener('keydown', e => {
        if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
        const review = e.target.closest?.('[data-misa-review]');
        if (!review) return;
        if (e.isComposing || e.keyCode === 229) {
            if (e.key === 'Enter') e.preventDefault();
            return;
        }
        if (e.key === 'Escape' && !e.repeat) {
            e.preventDefault();
            review.querySelector('button[aria-label="Cancel"]')?.click();
        }
    });
})();
"#;

/// Defines `showAppearance`, which puts the appearance attributes on the root
/// element, and keeps the `dark` class right: on for the dark theme, and for
/// the system theme while the Mac is dark.
const APPEARANCE: &str = "(function(){var m=window.matchMedia('(prefers-color-scheme: dark)'),r=document.documentElement;\
function d(){var t=r.getAttribute('data-theme');r.classList.toggle('dark',t==='dark'||(t!=='light'&&m.matches))}\
window.showAppearance=function(a){for(var k in a)r.setAttribute(k,a[k]);d()};m.addEventListener('change',d)})();";

/// The script that makes the page look as `prefs` says, at once.
pub fn show_appearance(prefs: &WindowPrefs) -> String {
    let attributes: Vec<String> = prefs.attributes().iter().map(|(name, value)| format!("\"{name}\":\"{value}\"")).collect();
    format!("window.showAppearance({{{}}})", attributes.join(","))
}

/// The text put inside the page's `<head>`. The page is drawn with `prefs` from its first picture on.
pub fn head(prefs: &WindowPrefs) -> String {
    let mut fonts = String::new();
    for (family, weight, bytes) in FONTS {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        fonts.push_str(&format!(
            "@font-face{{font-family:\"{family}\";font-weight:{weight};font-style:normal;src:url(data:font/otf;base64,{data}) format(\"opentype\")}}"
        ));
    }
    format!("{CONTENT_RULES}<style>{fonts}</style><style>{CSS}</style><script>{REVIEW_FOCUS}{APPEARANCE}{}</script>", show_appearance(prefs))
}

/// Export static synthetic states only. Keep every appearance and render
/// separate, including repeated renders from one test.
#[cfg(test)]
pub fn keep_sample(body: String) -> String {
    keep_case("default", body, &WindowPrefs::default())
}

#[cfg(test)]
pub fn keep_case(case: &str, body: String, prefs: &WindowPrefs) -> String {
    use std::io::Write;
    if let Some(folder) = std::env::var_os("MISA_WINDOW_SAMPLES") {
        let name = std::thread::current().name().unwrap_or("page").replace("::", ".");
        assert!(!case.is_empty() && case.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
        assert!(name.chars().all(|c| c.is_alphanumeric() || "._-".contains(c)));
        let appearance = prefs.attributes().map(|(_, value)| value).join("-");
        let path = std::path::Path::new(&folder);
        let page = format!("<!doctype html><html><head><meta charset=\"utf-8\">{}</head><body>{body}</body></html>", head(prefs));
        for index in 1.. {
            let file = path.join(format!("{name}.{case}.{appearance}.{index}.html"));
            match std::fs::File::create_new(file) {
                Ok(mut output) => {
                    output.write_all(page.as_bytes()).unwrap();
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("Cannot export sample: {e}"),
            }
        }
    }
    body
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
    fn neutral_surfaces_and_accessible_control_colours_are_bundled() {
        // The neutral theme, as Tailwind writes it.
        let light = [
            "--radius:.625rem",
            "--background:oklch(100% 0 0)",
            "--foreground:oklch(14.5% 0 0)",
            "--primary:oklch(20.5% 0 0)",
            "--primary-foreground:oklch(98.5% 0 0)",
            "--muted:oklch(97% 0 0)",
            "--muted-foreground:oklch(49% 0 0)",
            "--destructive:oklch(51% .19 27)",
            "--border:oklch(92.2% 0 0)",
            "--ring:oklch(45% 0 0)",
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
        let head = head(&WindowPrefs::default());
        assert!(head.starts_with("<meta http-equiv=\"Content-Security-Policy\""));
        assert_eq!(head.matches("@font-face").count(), 6);
        assert!(head.contains("--background:oklch(100% 0 0)"));
        for loads in ["url(http", "url(\"http", "url('http", "@import", "src=\"http", "href=\"http"] {
            assert!(!head.contains(loads), "the page must load nothing from the network, found {loads}");
        }
    }

    #[test]
    fn the_page_starts_with_the_saved_appearance_and_a_change_is_one_script() {
        use crate::window_prefs::{Accent, Density, Motion, TextSize, Theme};
        let chosen = WindowPrefs {
            theme: Theme::Dark,
            accent: Accent::Blue,
            text_size: TextSize::Large,
            density: Density::Compact,
            motion: Motion::Off,
            ..WindowPrefs::default()
        };
        let script = show_appearance(&chosen);
        assert_eq!(
            script,
            r#"window.showAppearance({"data-theme":"dark","data-accent":"blue","data-text-size":"large","data-density":"compact","data-motion":"off"})"#
        );
        let head = head(&chosen);
        assert!(head.contains("window.showAppearance=function") && head.ends_with(&format!("{script}</script>")));
        assert!(show_appearance(&WindowPrefs::default()).contains(r#""data-theme":"system""#));
    }

    /// A custom property's value in one block of the compiled CSS.
    fn token(selector: &str, name: &str) -> String {
        let block = block(selector);
        let start = block.find(&format!("{name}:")).unwrap_or_else(|| panic!("{selector} has no {name}")) + name.len() + 1;
        block[start..].split(';').next().unwrap().to_string()
    }

    /// How bright an `oklch(L% C H)` colour is, as WCAG counts it.
    fn luminance(colour: &str) -> f64 {
        let numbers: Vec<f64> = colour
            .trim_start_matches("oklch(")
            .trim_end_matches(')')
            .split_whitespace()
            .map(|part| part.trim_end_matches('%').parse().unwrap_or_else(|_| panic!("{colour}")))
            .collect();
        let (l, c, h) = (numbers[0] / 100.0, numbers[1], numbers[2].to_radians());
        let (a, b) = (c * h.cos(), c * h.sin());
        let cube = |x: f64| x * x * x;
        let (l_, m_, s_) = (
            cube(l + 0.3963377774 * a + 0.2158037573 * b),
            cube(l - 0.1055613458 * a - 0.0638541728 * b),
            cube(l - 0.0894841775 * a - 1.2914855480 * b),
        );
        let red = 4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_;
        let green = -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_;
        let blue = -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_;
        0.2126 * red.clamp(0.0, 1.0) + 0.7152 * green.clamp(0.0, 1.0) + 0.0722 * blue.clamp(0.0, 1.0)
    }

    fn contrast(one: &str, other: &str) -> f64 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn shared_controls_have_visible_focus_and_readable_edges() {
        for theme in [":root", ".dark"] {
            for surface in ["--background", "--card", "--muted", "--sidebar"] {
                for (role, minimum) in [("--input", 3.), ("--ring", 3.), ("--muted-foreground", 4.5),
                    ("--destructive", 4.5), ("--foreground", 4.5)] {
                    let ratio = contrast(&token(theme, role), &token(theme, surface));
                    assert!(ratio >= minimum, "{theme} {role} against {surface}: {ratio:.2}:1 below {minimum}");
                }
            }
        }
    }

    #[test]
    fn every_accent_keeps_text_readable_in_both_themes() {
        use crate::window_prefs::Accent;
        assert!((contrast("oklch(100% 0 0)", "oklch(0% 0 0)") - 21.0).abs() < 0.1);
        for accent in Accent::ALL.iter().filter(|accent| **accent != Accent::Neutral) {
            for (theme, background) in [("", token(":root", "--background")), (".dark", token(".dark", "--background"))] {
                let selector = format!("{theme}[data-accent={}]", accent.name());
                let primary = token(&selector, "--primary");
                // Text on a primary button, and primary-coloured text on the page.
                for (pair, against) in [("its text", token(&selector, "--primary-foreground")), ("the page", background)] {
                    let ratio = contrast(&primary, &against);
                    assert!(ratio >= 4.5, "{selector}: primary against {pair} is {ratio:.2}:1");
                }
                assert_eq!(token(&selector, "--sidebar-primary"), primary);
                assert_eq!(token(&selector, "--ring"), primary);
            }
        }
    }

    #[test]
    fn the_control_gets_the_hover_instead_of_the_svg_with_its_own_title() {
        assert!(CSS.contains("[title]>svg{pointer-events:none}"));
    }

    #[test]
    fn text_size_density_and_motion_each_have_their_rule() {
        for rule in [
            ":root[data-text-size=small]{font-size:",
            ":root[data-text-size=large]{font-size:",
            ":root[data-density=compact]{--density:",
            ":root[data-motion=off] :not(.animate-spin)",
            "prefers-reduced-motion",
        ] {
            assert!(CSS.contains(rule), "the compiled CSS lacks {rule}");
        }
        // A spinner shows that work goes on, so it turns even with motion off.
        assert!(CSS.contains(":not(.animate-spin)"));
    }
}
