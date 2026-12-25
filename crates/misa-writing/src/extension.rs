//! Decides whether an extension's manifest is acceptable, which script files
//! it names, what its content digest is, and how its actions are addressed.

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub identifier: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    pub actions: Vec<ExtAction>,
}

// serde cannot combine `flatten` with `deny_unknown_fields`, so this struct
// does not carry it; `parse` checks each action's field names itself.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct ExtAction {
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(flatten)]
    pub run: Run,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Run {
    Url { url: String },
    Shell { script: String },
    Applescript { script: String },
    Javascript { script: String },
    Shortcut { name: String },
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_QUERY_CHARS: usize = 2_000;
const QUERY_PLACEHOLDER: &str = "{query}";

impl Run {
    fn script(&self) -> Option<&str> {
        match self {
            Run::Shell { script } | Run::Applescript { script } | Run::Javascript { script } => Some(script),
            Run::Url { .. } | Run::Shortcut { .. } => None,
        }
    }
}

fn char_count_within(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.chars().take(max + 1).count())
}

fn has_control_chars(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn unknown_action_field(json: &serde_json::Value) -> Result<(), String> {
    let Some(actions) = json.get("actions").and_then(serde_json::Value::as_array) else {
        return Ok(());
    };
    for (index, action) in actions.iter().enumerate() {
        let Some(fields) = action.as_object() else {
            continue;
        };
        let own_field = match fields.get("type").and_then(serde_json::Value::as_str) {
            Some("url") => "url",
            Some("shell" | "applescript" | "javascript") => "script",
            Some("shortcut") => "name",
            _ => return Err(format!("actions[{index}].type: must be url, shell, applescript, javascript or shortcut")),
        };
        if let Some(unknown) = fields.keys().find(|key| !["title", "icon", "type", own_field].contains(&key.as_str())) {
            return Err(format!("actions[{index}].{unknown}: not a field of this action type"));
        }
    }
    Ok(())
}

fn check(manifest: &Manifest) -> Result<(), String> {
    let identifier = &manifest.identifier;
    let allowed = identifier.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    if !char_count_within(identifier, 3, 80) || !allowed || identifier.starts_with(['.', '-']) || identifier.ends_with(['.', '-']) {
        return Err("identifier: needs 3 to 80 of a-z, 0-9, '.' and '-', with a letter or digit first and last".into());
    }
    if !char_count_within(&manifest.name, 1, 60) || has_control_chars(&manifest.name) {
        return Err("name: needs 1 to 60 characters and no control characters".into());
    }
    if !(1..=30).contains(&manifest.actions.len()) {
        return Err("actions: needs 1 to 30 actions".into());
    }
    for (index, action) in manifest.actions.iter().enumerate() {
        if !char_count_within(&action.title, 1, 60) || has_control_chars(&action.title) {
            return Err(format!("actions[{index}].title: needs 1 to 60 characters and no control characters"));
        }
        match &action.run {
            Run::Url { url } => {
                if !(url.starts_with("https://") || url.starts_with("http://")) || !url.contains(QUERY_PLACEHOLDER) {
                    return Err(format!("actions[{index}].url: must start with https:// or http:// and contain {QUERY_PLACEHOLDER}"));
                }
            }
            Run::Shell { script } | Run::Applescript { script } | Run::Javascript { script } => {
                // The allowed set has no '/' or '\\', so a name can never leave the extension folder.
                let allowed = script.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
                if !char_count_within(script, 1, 100) || !allowed || script.starts_with('.') {
                    return Err(format!(
                        "actions[{index}].script: needs a file name of 1 to 100 of A-Z, a-z, 0-9, '.', '_' and '-', not starting with '.'"
                    ));
                }
            }
            Run::Shortcut { name } => {
                if !char_count_within(name, 1, 100) || has_control_chars(name) {
                    return Err(format!("actions[{index}].name: needs 1 to 100 characters and no control characters"));
                }
            }
        }
    }
    Ok(())
}

pub fn parse(json: &str) -> Result<Manifest, String> {
    if json.len() > MAX_MANIFEST_BYTES {
        return Err("manifest: larger than 64 KiB".into());
    }
    let value: serde_json::Value = serde_json::from_str(json).map_err(|error| format!("manifest: {error}"))?;
    unknown_action_field(&value)?;
    let manifest: Manifest = serde_json::from_value(value).map_err(|error| format!("manifest: {error}"))?;
    check(&manifest)?;
    Ok(manifest)
}

pub fn script_files(manifest: &Manifest) -> Vec<&str> {
    let mut files: Vec<&str> = manifest.actions.iter().filter_map(|action| action.run.script()).collect();
    files.sort_unstable();
    files.dedup();
    files
}

pub fn digest(manifest_json: &[u8], scripts: &[(&str, &[u8])]) -> String {
    use sha2::{Digest, Sha256};

    // Each part is hashed after its length, so bytes cannot move from one part to the next unnoticed.
    fn update_with_length(hasher: &mut Sha256, part: &[u8]) {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }

    let mut hasher = Sha256::new();
    update_with_length(&mut hasher, manifest_json);
    for (name, content) in scripts {
        update_with_length(&mut hasher, name.as_bytes());
        update_with_length(&mut hasher, content);
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn fill_url(template: &str, text: &str) -> String {
    let mut encoded = String::new();
    for c in text.chars().take(MAX_QUERY_CHARS) {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') {
            encoded.push(c);
        } else {
            let mut utf8 = [0u8; 4];
            for byte in c.encode_utf8(&mut utf8).bytes() {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    template.replace(QUERY_PLACEHOLDER, &encoded)
}

pub fn action_id(identifier: &str, index: usize) -> String {
    format!("ext:{identifier}:{index}")
}

pub fn parse_action_id(id: &str) -> Option<(&str, usize)> {
    let (identifier, index) = id.strip_prefix("ext:")?.rsplit_once(':')?;
    // `parse` alone would also accept a leading '+'.
    if identifier.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((identifier, index.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{
        "identifier": "com.example.tools",
        "name": "Tools",
        "description": "Handy things",
        "version": "1.0.0",
        "actions": [
            {"title": "Search docs", "icon": "magnifier", "type": "url", "url": "https://example.com/?q={query}"},
            {"title": "Run", "type": "shell", "script": "run.sh"},
            {"title": "Tell", "type": "applescript", "script": "a.scpt"},
            {"title": "Eval", "type": "javascript", "script": "run.sh"},
            {"title": "Shortcut", "type": "shortcut", "name": "My Shortcut"}
        ]
    }"#;

    fn with_action(action: &str) -> String {
        format!(r#"{{"identifier":"com.example.x","name":"X","actions":[{action}]}}"#)
    }

    fn error_of(json: &str) -> String {
        parse(json).expect_err("must be refused")
    }

    #[test]
    fn parse_accepts_a_full_manifest() {
        let manifest = parse(GOOD).expect("valid manifest");
        assert_eq!(manifest.identifier, "com.example.tools");
        assert_eq!(manifest.actions.len(), 5);
        assert_eq!(manifest.actions[0].icon, "magnifier");
        assert_eq!(manifest.actions[0].run, Run::Url { url: "https://example.com/?q={query}".into() });
        assert_eq!(manifest.actions[1].run, Run::Shell { script: "run.sh".into() });
        assert_eq!(manifest.actions[4].run, Run::Shortcut { name: "My Shortcut".into() });
    }

    #[test]
    fn parse_fills_optional_fields_and_round_trips() {
        let manifest = parse(&with_action(r#"{"title":"שלום héllo","type":"url","url":"http://x/{query}"}"#)).expect("valid");
        assert_eq!(manifest.description, "");
        assert_eq!(manifest.version, "");
        assert_eq!(manifest.actions[0].icon, "");
        let json = serde_json::to_string(&manifest).expect("serialises");
        assert_eq!(parse(&json), Ok(manifest));
    }

    #[test]
    fn parse_names_the_identifier_when_it_is_wrong() {
        for identifier in ["", "ab", "AB.c", ".abc", "abc-", "a b c", "héllo", "../x", &"a".repeat(81)] {
            let json = format!(r#"{{"identifier":"{identifier}","name":"X","actions":[{{"title":"T","type":"shortcut","name":"S"}}]}}"#);
            assert!(error_of(&json).contains("identifier"), "{identifier:?}");
        }
    }

    #[test]
    fn parse_names_the_name_and_the_actions_when_they_are_wrong() {
        let action = r#"{"title":"T","type":"shortcut","name":"S"}"#;
        let no_name = format!(r#"{{"identifier":"com.x","name":"","actions":[{action}]}}"#);
        assert!(error_of(&no_name).starts_with("name"));
        let long_name = format!(r#"{{"identifier":"com.x","name":"{}","actions":[{action}]}}"#, "é".repeat(61));
        assert!(error_of(&long_name).starts_with("name"));
        assert!(error_of(r#"{"identifier":"com.x","name":"X","actions":[]}"#).starts_with("actions"));
        let many = vec![action; 31].join(",");
        assert!(error_of(&format!(r#"{{"identifier":"com.x","name":"X","actions":[{many}]}}"#)).starts_with("actions"));
        let thirty = vec![action; 30].join(",");
        assert!(parse(&format!(r#"{{"identifier":"com.x","name":"X","actions":[{thirty}]}}"#)).is_ok());
    }

    #[test]
    fn parse_names_the_action_field_that_is_wrong() {
        let cases = [
            (r#"{"title":"","type":"shortcut","name":"S"}"#, "actions[0].title"),
            (r#"{"title":"T","type":"url","url":"ftp://x/{query}"}"#, "actions[0].url"),
            (r#"{"title":"T","type":"url","url":"https://x/no-placeholder"}"#, "actions[0].url"),
            (r#"{"title":"T","type":"url","url":"javascript:alert('{query}')"}"#, "actions[0].url"),
            (r#"{"title":"T","type":"shell","script":"../x.sh"}"#, "actions[0].script"),
            (r#"{"title":"T","type":"shell","script":".hidden"}"#, "actions[0].script"),
            (r#"{"title":"T","type":"applescript","script":"a/b.scpt"}"#, "actions[0].script"),
            (r#"{"title":"T","type":"javascript","script":"a\\b.js"}"#, "actions[0].script"),
            (r#"{"title":"T","type":"shell","script":""}"#, "actions[0].script"),
            (r#"{"title":"T","type":"shell","script":"x y.sh"}"#, "actions[0].script"),
            (r#"{"title":"T","type":"shortcut","name":""}"#, "actions[0].name"),
            (r#"{"title":"T","type":"shortcut","name":"a\u0000b"}"#, "actions[0].name"),
            (r#"{"title":"T","type":"shortcut","name":"S","extra":1}"#, "actions[0].extra"),
            (r#"{"title":"T","type":"url","url":"https://x/{query}","script":"x.sh"}"#, "actions[0].script"),
        ];
        for (action, field) in cases {
            let error = error_of(&with_action(action));
            assert!(error.starts_with(field), "{action} gave {error:?}");
        }
        let second = format!(r#"{{"title":"T","type":"shortcut","name":"S"}},{}"#, r#"{"title":"T","type":"shell","script":"../x.sh"}"#);
        assert!(error_of(&with_action(&second)).starts_with("actions[1].script"));
    }

    #[test]
    fn parse_refuses_unknown_fields_types_and_broken_json() {
        assert!(error_of(r#"{"identifier":"com.x","name":"X","actions":[],"extra":true}"#).contains("extra"));
        assert!(error_of(&with_action(r#"{"title":"T","type":"python","script":"x.py"}"#)).contains("actions"));
        assert!(error_of(&with_action(r#"{"title":"T","script":"x.py"}"#)).contains("actions"));
        assert!(error_of(r#"{"name":"X","actions":[]}"#).contains("identifier"));
        for broken in ["", "{", "[]", "null", "{}%", "\u{0}", "שלום"] {
            assert!(error_of(broken).starts_with("manifest"), "{broken:?}");
        }
    }

    #[test]
    fn parse_refuses_input_over_the_size_limit() {
        let padding = " ".repeat(64 * 1024);
        assert!(error_of(&format!("{GOOD}{padding}")).starts_with("manifest"));
        let deep = "[".repeat(100_000);
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn script_files_are_distinct_and_sorted() {
        let manifest = parse(GOOD).expect("valid manifest");
        assert_eq!(script_files(&manifest), ["a.scpt", "run.sh"]);
        let none = parse(&with_action(r#"{"title":"T","type":"shortcut","name":"S"}"#)).expect("valid");
        assert!(script_files(&none).is_empty());
    }

    #[test]
    fn script_files_of_a_hand_built_manifest_are_returned_as_written() {
        let manifest = Manifest {
            identifier: String::new(),
            name: String::new(),
            description: String::new(),
            version: String::new(),
            actions: vec![ExtAction { title: String::new(), icon: String::new(), run: Run::Shell { script: "../x.sh".into() } }],
        };
        assert_eq!(script_files(&manifest), ["../x.sh"]);
    }

    #[test]
    fn digest_matches_a_known_sha_256_value() {
        assert_eq!(digest(b"", &[]), "af5570f5a1810b7af78caf4bc70a660f0df51e42baf91d4de5b2328de0e83dfc");
        assert_eq!(
            digest(b"{}", &[("a.sh", b"hi")]),
            "ee90c9f0e8d4a0b11ec365bbc982a8f8da157e0bd0878d8de7865d83c8a92b9c"
        );
    }

    #[test]
    fn digest_changes_when_bytes_move_between_parts_or_scripts_swap() {
        let moved_a = digest(b"m", &[("ab", b"c")]);
        let moved_b = digest(b"m", &[("a", b"bc")]);
        assert_ne!(moved_a, moved_b);
        assert_ne!(digest(b"ma", &[]), digest(b"m", &[("a", b"")]));
        assert_ne!(digest(b"m", &[("a", b"1"), ("b", b"2")]), digest(b"m", &[("b", b"2"), ("a", b"1")]));
        assert_eq!(moved_a, digest(b"m", &[("ab", b"c")]));
    }

    #[test]
    fn digest_of_large_and_odd_input_is_lower_case_hex() {
        let big = vec![0xFFu8; 1_000_000];
        let value = digest(&big, &[("../x.sh", &big), ("שלום", b"\0")]);
        assert_eq!(value.len(), 64);
        assert!(value.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    }

    #[test]
    fn fill_url_percent_encodes_the_text() {
        assert_eq!(
            fill_url("https://x.com/?q={query}&again={query}", "a b&c/é%"),
            "https://x.com/?q=a%20b%26c%2F%C3%A9%25&again=a%20b%26c%2F%C3%A9%25"
        );
        assert_eq!(fill_url("{query}", "Az09-._~"), "Az09-._~");
        assert_eq!(fill_url("{query}", "שלום"), "%D7%A9%D7%9C%D7%95%D7%9D");
    }

    #[test]
    fn fill_url_without_text_or_placeholder() {
        assert_eq!(fill_url("https://x.com/", "ignored"), "https://x.com/");
        assert_eq!(fill_url("https://x.com/?q={query}", ""), "https://x.com/?q=");
        assert_eq!(fill_url("", "x"), "");
    }

    #[test]
    fn fill_url_cuts_long_text_and_never_refills_the_text() {
        assert_eq!(fill_url("{query}", &"a".repeat(3_000)).len(), 2_000);
        assert_eq!(fill_url("{query}", &"é".repeat(3_000)).len(), 2_000 * 6);
        assert_eq!(fill_url("q={query}", "{query}\r\n#?"), "q=%7Bquery%7D%0D%0A%23%3F");
    }

    #[test]
    fn action_id_round_trips() {
        assert_eq!(action_id("com.x.y", 3), "ext:com.x.y:3");
        assert_eq!(parse_action_id("ext:com.x.y:3"), Some(("com.x.y", 3)));
        assert_eq!(parse_action_id(&action_id("a-b.c", usize::MAX)), Some(("a-b.c", usize::MAX)));
        assert_eq!(parse_action_id("ext:a:b:2"), Some(("a:b", 2)));
    }

    #[test]
    fn parse_action_id_refuses_other_shapes() {
        let long = "ext:".repeat(100_000);
        for id in ["", "ext:", "ext::1", "ext:a", "ext:a:", "foo:a:1", "ext:a:-1", "ext:a:+1", "ext:a:1 ", "ext:a:99999999999999999999999", "ext:a:１", "rephrase", "שלום:é:1", long.as_str()] {
            assert_eq!(parse_action_id(id), None, "{id:?}");
        }
    }
}
