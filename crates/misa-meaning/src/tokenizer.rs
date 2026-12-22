//! Turns text into the search model's token ids.
//!
//! The model's `tokenizer.json` describes a byte-level BPE whose token ids
//! follow its merge order, so a token's id is also its merge priority. That
//! is the form `tiktoken-rs` runs. `load` checks every setting this relies on
//! and refuses a file that differs, so a new model cannot be read wrongly.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use tiktoken_rs::{CoreBPE, Rank};

pub(crate) struct Tokenizer {
    bpe: CoreBPE,
    /// Tokens matched in the raw text before the BPE runs.
    added: Vec<AddedToken>,
    word_char: Regex,
    /// Put before and after every text.
    start: Rank,
    end: Rank,
}

#[derive(Deserialize)]
struct TokenizerFile {
    normalizer: Option<Value>,
    pre_tokenizer: Value,
    post_processor: Value,
    model: BpeModel,
    added_tokens: Vec<AddedToken>,
}

#[derive(Deserialize)]
struct BpeModel {
    #[serde(rename = "type")]
    kind: String,
    vocab: HashMap<String, Rank>,
    merges: Vec<Merge>,
    ignore_merges: bool,
    byte_fallback: bool,
    dropout: Option<f64>,
    continuing_subword_prefix: Option<String>,
    end_of_word_suffix: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Merge {
    Text(String),
    Pair([String; 2]),
}

#[derive(Deserialize)]
struct AddedToken {
    id: Rank,
    content: String,
    /// Only matched when no word character touches it.
    single_word: bool,
    lstrip: bool,
    rstrip: bool,
}

impl Tokenizer {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let file: TokenizerFile = serde_json::from_str(&text)?;
        let model = &file.model;

        ensure!(file.normalizer.is_none(), "the tokenizer has a normalizer");
        ensure!(
            model.kind == "BPE"
                && model.ignore_merges
                && !model.byte_fallback
                && model.dropout.is_none()
                && model.continuing_subword_prefix.is_none()
                && model.end_of_word_suffix.is_none(),
            "the tokenizer is not a plain byte-level BPE"
        );
        ensure!(
            file.added_tokens.iter().all(|t| !t.lstrip && !t.rstrip),
            "the tokenizer strips spaces around added tokens"
        );

        let pre = &file.pre_tokenizer;
        let split = &pre["pretokenizers"][0];
        let byte_level = &pre["pretokenizers"][1];
        ensure!(
            pre["type"] == "Sequence"
                && pre["pretokenizers"].as_array().map(Vec::len) == Some(2)
                && split["type"] == "Split"
                && split["behavior"] == "Isolated"
                && split["invert"] == false
                && byte_level["type"] == "ByteLevel"
                && byte_level["add_prefix_space"] == false
                && byte_level["use_regex"] == false,
            "the tokenizer splits text in an unexpected way"
        );
        let pattern = split["pattern"]["Regex"]
            .as_str()
            .context("the tokenizer's split pattern is missing")?;

        let post = &file.post_processor;
        let single = post["single"].as_array();
        ensure!(
            post["type"] == "TemplateProcessing"
                && single.map(Vec::len) == Some(3)
                && post["single"][1]["Sequence"]["id"] == "A",
            "the tokenizer wraps text in an unexpected way"
        );
        let wrapper = |at: usize| -> Result<Rank> {
            let name = post["single"][at]["SpecialToken"]["id"]
                .as_str()
                .context("the tokenizer's wrapping token is missing")?;
            let id = post["special_tokens"][name]["ids"][0]
                .as_u64()
                .context("the tokenizer's wrapping token has no id")?;
            Ok(Rank::try_from(id)?)
        };

        let alphabet = byte_level_alphabet();
        let mut encoder = HashMap::with_capacity(model.vocab.len());
        for (token, &id) in &model.vocab {
            let bytes = token
                .chars()
                .map(|c| alphabet.get(&c).copied())
                .collect::<Option<Vec<u8>>>()
                .with_context(|| format!("token {id} is not byte-level text"))?;
            encoder.insert(bytes, id);
        }
        check_ids_follow_merges(model)?;

        Ok(Self {
            bpe: CoreBPE::new(encoder.into_iter().collect(), Default::default(), pattern)?,
            start: wrapper(0)?,
            end: wrapper(2)?,
            added: file.added_tokens,
            word_char: Regex::new(r"[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}]")?,
        })
    }

    /// The ids of `text`, wrapped and cut to at most `max_tokens`.
    pub(crate) fn encode(&self, text: &str, max_tokens: usize) -> Vec<Rank> {
        let mut ids = vec![self.start];
        let mut rest = 0;
        while let Some((start, end, id)) = self.next_added(text, rest) {
            ids.extend(self.bpe.encode_ordinary(&text[rest..start]));
            ids.push(id);
            rest = end;
        }
        ids.extend(self.bpe.encode_ordinary(&text[rest..]));
        ids.truncate(max_tokens.max(2) - 1);
        ids.push(self.end);
        ids
    }

    /// The first added token in `text` from byte `from`, as start, end and id.
    fn next_added(&self, text: &str, from: usize) -> Option<(usize, usize, Rank)> {
        let mut search = from;
        loop {
            let (start, token) = self
                .added
                .iter()
                .filter_map(|t| text[search..].find(&t.content).map(|at| (search + at, t)))
                .min_by_key(|(at, t)| (*at, std::cmp::Reverse(t.content.len())))?;
            let end = start + token.content.len();
            if token.single_word && !self.stands_alone(text, start, end) {
                search = start + text[start..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
            return Some((start, end, token.id));
        }
    }

    fn stands_alone(&self, text: &str, start: usize, end: usize) -> bool {
        let is_word = |c: char| self.word_char.is_match(c.encode_utf8(&mut [0; 4]));
        !text[..start].chars().next_back().is_some_and(is_word)
            && !text[end..].chars().next().is_some_and(is_word)
    }
}

/// `tiktoken-rs` merges by token id, the file by merge order. They agree only
/// when ids never go down along the merge list.
fn check_ids_follow_merges(model: &BpeModel) -> Result<()> {
    let mut last = 0;
    for merge in &model.merges {
        let (left, right) = match merge {
            Merge::Text(text) => text.split_once(' ').context("a merge has no space")?,
            Merge::Pair([left, right]) => (left.as_str(), right.as_str()),
        };
        let Some(&id) = model.vocab.get(&format!("{left}{right}")) else {
            bail!("a merge makes a token that is not in the vocabulary");
        };
        ensure!(
            id >= last,
            "the tokenizer's ids do not follow its merge order"
        );
        last = id;
    }
    Ok(())
}

/// The characters byte-level BPE uses for each byte: printable bytes stand for
/// themselves, the rest get the characters from U+0100 on, in byte order.
fn byte_level_alphabet() -> HashMap<char, u8> {
    let mut next = 0x100;
    (0..=255u8)
        .map(|byte| {
            let c = if matches!(byte, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF) {
                char::from(byte)
            } else {
                next += 1;
                char::from_u32(next - 1).expect("U+0100 to U+0143 are characters")
            };
            (c, byte)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tokenizer whose vocabulary is every byte (ids 0 to 255) plus the
    /// given merges, with "<|x|>" as a whole-word token and 301 and 302 as
    /// the wrapping tokens.
    fn tokenizer_with(merges: &[(&str, Rank)]) -> Result<Tokenizer> {
        let mut vocab: serde_json::Map<String, Value> = byte_level_alphabet()
            .into_iter()
            .map(|(c, byte)| (c.to_string(), Value::from(byte)))
            .collect();
        for (merge, id) in merges {
            vocab.insert(merge.replace(' ', ""), Value::from(*id));
        }
        let merges: Vec<&str> = merges.iter().map(|(merge, _)| *merge).collect();
        let added = |id: Rank, content: &str, single_word: bool| {
            serde_json::json!({ "id": id, "content": content, "single_word": single_word,
                "lstrip": false, "rstrip": false, "normalized": false, "special": !single_word })
        };
        let file = serde_json::json!({
            "normalizer": null,
            "pre_tokenizer": { "type": "Sequence", "pretokenizers": [
                { "type": "Split", "pattern": { "Regex": "[a-z]+|[^a-z]" },
                  "behavior": "Isolated", "invert": false },
                { "type": "ByteLevel", "add_prefix_space": false, "trim_offsets": true,
                  "use_regex": false }
            ] },
            "post_processor": {
                "type": "TemplateProcessing",
                "single": [
                    { "SpecialToken": { "id": "<|s|>", "type_id": 0 } },
                    { "Sequence": { "id": "A", "type_id": 0 } },
                    { "SpecialToken": { "id": "<|e|>", "type_id": 0 } }
                ],
                "special_tokens": {
                    "<|s|>": { "id": "<|s|>", "ids": [301], "tokens": ["<|s|>"] },
                    "<|e|>": { "id": "<|e|>", "ids": [302], "tokens": ["<|e|>"] }
                }
            },
            "model": { "type": "BPE", "vocab": vocab, "merges": merges, "ignore_merges": true,
                "byte_fallback": false, "dropout": null, "continuing_subword_prefix": null,
                "end_of_word_suffix": null },
            "added_tokens": [added(300, "<|x|>", true), added(301, "<|s|>", false),
                added(302, "<|e|>", false)]
        });
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("tokenizer.json");
        std::fs::write(&path, file.to_string())?;
        Tokenizer::load(&path)
    }

    #[test]
    fn a_text_is_merged_and_wrapped() {
        let tokenizer = tokenizer_with(&[("a b", 256), ("ab c", 257)]).unwrap();
        assert_eq!(tokenizer.encode("abc", 512), [301, 257, 302]);
        assert_eq!(tokenizer.encode("", 512), [301, 302]);
    }

    #[test]
    fn a_long_text_is_cut_but_keeps_both_wrapping_tokens() {
        let tokenizer = tokenizer_with(&[]).unwrap();
        let ids = tokenizer.encode("abcdefgh", 5);
        assert_eq!(ids, [301, 97, 98, 99, 302]);
    }

    #[test]
    fn a_whole_word_token_is_matched_only_when_nothing_touches_it() {
        let tokenizer = tokenizer_with(&[]).unwrap();
        assert_eq!(tokenizer.encode(" <|x|>.", 512), [301, 32, 300, 46, 302]);
        let inside_a_word = tokenizer.encode("a<|x|>", 512);
        assert!(!inside_a_word.contains(&300));
        assert_eq!(inside_a_word.len(), 2 + 6);
    }

    #[test]
    fn a_tokenizer_whose_ids_do_not_follow_its_merges_is_refused() {
        let error = tokenizer_with(&[("b a", 257), ("a b", 256)])
            .err()
            .expect("the tokenizer should be refused");
        assert!(error.to_string().contains("merge order"), "{error}");
    }
}
