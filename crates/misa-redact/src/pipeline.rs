//! Regex redaction pass with a per-string cache.
//!
//! 1. **Run the regex pass.** Cheap, deterministic, on-device.
//!    Catches the "obvious" stuff — emails, cards, JWTs, private-key
//!    blocks, connection strings.
//! 2. **Cache hit on the (text, regex_version) tuple** ends the call —
//!    the regex pass runs at most once per unique input.
//!
//! Span coordinates returned by the pipeline refer to the **original**
//! input.

use async_trait::async_trait;

use crate::{
    adapters::regex::{self as regex_adapter, RegexRedactor},
    cache::{cache_key, RedactionCache},
    span::TextRedactionPolicy,
    RedactError, RedactedSpan, RedactionOutput, Redactor,
};

/// Drop spans whose label isn't in the policy, then rebuild `redacted`
/// from `input` using only the surviving spans' placeholders. Caller
/// must already have `spans` anchored to `input`.
fn apply_policy(out: RedactionOutput, policy: &TextRedactionPolicy) -> RedactionOutput {
    let kept: Vec<RedactedSpan> = out
        .spans
        .into_iter()
        .filter(|s| policy.allows(s.label, s.subtype.as_deref()))
        .collect();
    let redacted = render_with_spans(&out.input, &kept);
    RedactionOutput {
        input: out.input,
        redacted,
        spans: kept,
    }
}

/// Same shape as `adapters::regex::render_redacted`, kept private here
/// to avoid widening the regex module's public surface.
fn render_with_spans(text: &str, spans: &[RedactedSpan]) -> String {
    if spans.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in spans {
        if span.start < cursor {
            // overlapping — defensive
            continue;
        }
        out.push_str(&text[cursor..span.start]);
        out.push_str(span.label.placeholder());
        cursor = span.end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Regex pass plus a policy filter and a result cache.
pub struct Pipeline {
    regex: RegexRedactor,
    policy: TextRedactionPolicy,
    cache: RedactionCache,
}

impl Pipeline {
    /// Regex pipeline with the default (secrets-only) policy.
    pub fn regex_only() -> Self {
        Self::regex_only_with_policy(TextRedactionPolicy::default())
    }

    /// Regex pipeline with an explicit policy.
    pub fn regex_only_with_policy(policy: TextRedactionPolicy) -> Self {
        Self {
            regex: RegexRedactor::new(),
            policy,
            cache: RedactionCache::with_defaults(),
        }
    }
}

#[async_trait]
impl Redactor for Pipeline {
    fn name(&self) -> &str {
        "pipeline+regex"
    }

    fn version(&self) -> u32 {
        self.regex.version() * 1_000
    }

    async fn redact_batch(&self, texts: &[String]) -> Result<Vec<RedactionOutput>, RedactError> {
        let mut out = Vec::with_capacity(texts.len());

        for text in texts {
            let key = cache_key(text, self.name(), self.version());
            if let Some(hit) = self.cache.get(&key).await {
                out.push((*hit).clone());
                continue;
            }

            let current = apply_policy(regex_adapter::redact_one(text), &self.policy);

            self.cache.insert(key, current.clone()).await;
            out.push(current);
        }

        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn regex_only_runs_without_ai_secret_policy() {
        // Default policy is `allow=[Secret]`, so a bare email is NOT
        // rewritten — only credentials are. This is the live shipping
        // policy as of v2.4.189; see TextRedactionPolicy docs.
        let p = Pipeline::regex_only();
        let out = p
            .redact("contact: alice@example.com sk-proj-ABCDEFGHIJKLMNOPQRST")
            .await
            .unwrap();
        assert!(out.redacted.contains("alice@example.com"));
        assert!(out.redacted.contains("[SECRET]"));
        assert_eq!(out.spans.len(), 1);
        assert_eq!(out.spans[0].label, crate::SpanLabel::Secret);
    }

    #[tokio::test]
    async fn default_policy_redacts_secrets_only() {
        // Comprehensive guard: emails, phones, names, addresses, etc.
        // must survive verbatim; only credentials are rewritten.
        let p = Pipeline::regex_only();
        let out = p
            .redact("Alice <alice@example.com> 415-555-0142 sk-proj-ABCDEFGHIJKLMNOPQRST")
            .await
            .unwrap();
        assert!(out.redacted.contains("Alice"));
        assert!(out.redacted.contains("alice@example.com"));
        assert!(out.redacted.contains("415-555-0142"));
        assert!(out.redacted.contains("[SECRET]"));
        assert!(out
            .spans
            .iter()
            .all(|s| s.label == crate::SpanLabel::Secret));
    }
}
