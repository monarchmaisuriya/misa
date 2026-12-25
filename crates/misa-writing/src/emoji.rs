//! Decides when typed text is an emoji shortcode query, which emoji answer
//! it and in what order, and which emoji count as recently used.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub glyph: String,
    pub name: String,
}

const QUERY_MIN_CHARS: usize = 2;
const QUERY_MAX_CHARS: usize = 30;

pub fn shortcode_query(before_cursor: &str) -> Option<(usize, &str)> {
    for (query_chars, (index, c)) in before_cursor.char_indices().rev().enumerate() {
        if c == ':' {
            let at_word_start = before_cursor[..index].chars().next_back().is_none_or(char::is_whitespace);
            if query_chars < QUERY_MIN_CHARS || !at_word_start {
                return None;
            }
            return Some((query_chars + 1, &before_cursor[index + 1..]));
        }
        let allowed = c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '+' | '-');
        if !allowed || query_chars == QUERY_MAX_CHARS {
            return None;
        }
    }
    None
}

pub fn search(query: &str, recent: &[String], limit: usize) -> Vec<Found> {
    let query = query.to_lowercase();
    // (recent position, name length) orders each group: recent glyphs in
    // `recent` order, then the shortest name, which is the closest match.
    let mut starting: Vec<((usize, usize), Found)> = Vec::new();
    let mut containing: Vec<((usize, usize), Found)> = Vec::new();
    for emoji in emojis::iter() {
        let (name, group) = match emoji.shortcodes().find(|code| code.starts_with(query.as_str())) {
            Some(name) => (name, &mut starting),
            None => match emoji.shortcodes().find(|code| code.contains(query.as_str())) {
                Some(name) => (name, &mut containing),
                None => continue,
            },
        };
        let glyph = emoji.as_str();
        let order = match recent.iter().position(|used| used == glyph) {
            Some(position) => (position, 0),
            None => (usize::MAX, name.len()),
        };
        group.push((order, Found { glyph: glyph.to_string(), name: name.to_string() }));
    }
    starting.sort_by_key(|(order, _)| *order);
    containing.sort_by_key(|(order, _)| *order);
    starting.into_iter().chain(containing).map(|(_, found)| found).take(limit).collect()
}

pub fn remember(recent: &mut Vec<String>, glyph: &str, cap: usize) {
    if glyph.is_empty() {
        return;
    }
    recent.retain(|used| used != glyph);
    recent.insert(0, glyph.to_string());
    recent.truncate(cap);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph_of(shortcode: &str) -> String {
        emojis::get_by_shortcode(shortcode).expect("shortcode exists").as_str().to_string()
    }

    #[test]
    fn query_after_a_colon_at_a_word_start() {
        assert_eq!(shortcode_query("hello :smi"), Some((4, "smi")));
        assert_eq!(shortcode_query(":+1"), Some((3, "+1")));
        assert_eq!(shortcode_query("line\n:a_b-9"), Some((6, "a_b-9")));
    }

    #[test]
    fn query_needs_two_to_thirty_allowed_chars() {
        assert_eq!(shortcode_query(":s"), None);
        assert_eq!(shortcode_query(":"), None);
        assert_eq!(shortcode_query(":Smile"), None);
        assert_eq!(shortcode_query(":smile "), None);
        assert_eq!(shortcode_query(":smi:le"), None);
        let thirty = format!(":{}", "a".repeat(30));
        assert_eq!(shortcode_query(&thirty), Some((31, &thirty[1..])));
        assert_eq!(shortcode_query(&format!(":{}", "a".repeat(31))), None);
    }

    #[test]
    fn query_is_refused_inside_words_times_and_hostile_text() {
        assert_eq!(shortcode_query("10:30"), None);
        assert_eq!(shortcode_query("x:smile"), None);
        assert_eq!(shortcode_query(""), None);
        assert_eq!(shortcode_query(":{}%"), None);
        assert_eq!(shortcode_query(":hé"), None);
        assert_eq!(shortcode_query(&"é".repeat(100_000)), None);
        assert_eq!(shortcode_query("héllo :ro"), Some((3, "ro")));
        assert_eq!(shortcode_query("שלום :cat"), Some((4, "cat")));
    }

    #[test]
    fn search_finds_an_emoji_by_its_shortcode() {
        let found = search("thinking", &[], 5);
        assert_eq!(found.first(), Some(&Found { glyph: "🤔".into(), name: "thinking".into() }));
        assert_eq!(search("rocket", &[], 1), vec![Found { glyph: "🚀".into(), name: "rocket".into() }]);
    }

    #[test]
    fn search_lists_prefix_matches_before_inner_matches() {
        let found = search("cat", &[], 500);
        let first_inner = found.iter().position(|item| !item.name.starts_with("cat")).expect("some inner matches");
        assert!(first_inner > 0);
        assert!(found[first_inner..].iter().all(|item| !item.name.starts_with("cat") && item.name.contains("cat")));
        let inner = search("umbsu", &[], 5);
        assert_eq!(inner.first().map(|item| item.name.as_str()), Some("thumbsup"));
    }

    #[test]
    fn search_puts_recent_glyphs_first_inside_each_group() {
        let cat_face = glyph_of("smiley_cat");
        let imp = glyph_of("smiling_imp");
        let recent = vec![imp.clone(), "not an emoji".to_string(), cat_face.clone()];
        let found = search("smil", &recent, 50);
        assert_eq!(found[0].glyph, imp);
        assert_eq!(found[1].glyph, cat_face);
        let usual = search("smil", &[], 50);
        assert_ne!(usual[0].glyph, imp);
    }

    #[test]
    fn search_respects_the_limit_and_has_no_duplicates() {
        assert!(search("smile", &[], 0).is_empty());
        assert_eq!(search("a", &[], 7).len(), 7);
        let all = search("a", &[], usize::MAX);
        let mut glyphs: Vec<&str> = all.iter().map(|item| item.glyph.as_str()).collect();
        let before = glyphs.len();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), before);
    }

    #[test]
    fn search_of_hostile_queries_finds_nothing() {
        assert!(search("{}%", &[], 5).is_empty());
        assert!(search("héllo", &[], 5).is_empty());
        assert!(search("שלום", &[], 5).is_empty());
        assert!(search(&"a".repeat(100_000), &[], 5).is_empty());
        assert_eq!(search("", &[], 3).len(), 3);
    }

    #[test]
    fn remember_moves_a_glyph_to_the_front() {
        let mut recent = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        remember(&mut recent, "c", 10);
        assert_eq!(recent, ["c", "a", "b"]);
        remember(&mut recent, "🤔", 10);
        assert_eq!(recent, ["🤔", "c", "a", "b"]);
    }

    #[test]
    fn remember_keeps_at_most_cap_entries() {
        let mut recent = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        remember(&mut recent, "d", 3);
        assert_eq!(recent, ["d", "a", "b"]);
        remember(&mut recent, "e", 0);
        assert!(recent.is_empty());
    }

    #[test]
    fn remember_ignores_an_empty_glyph_and_removes_old_duplicates() {
        let mut recent = vec!["a".to_string(), "b".to_string(), "a".to_string()];
        remember(&mut recent, "", 10);
        assert_eq!(recent, ["a", "b", "a"]);
        remember(&mut recent, "a", 10);
        assert_eq!(recent, ["a", "b"]);
        remember(&mut recent, &"é".repeat(100_000), 1);
        assert_eq!(recent.len(), 1);
    }
}
