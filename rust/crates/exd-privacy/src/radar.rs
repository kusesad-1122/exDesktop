//! Chat-scoped keyword radar with literal, whole-word and regex rules.
use exd_proto::ChatType;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Where a rule is allowed to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    /// All chats.
    Any,
    /// Direct and secret chats.
    Private,
    /// Basic groups and supergroups.
    Group,
    /// Broadcast channels.
    Channel,
}
impl Scope {
    fn includes(self, kind: Option<ChatType>) -> bool {
        match self {
            Self::Any => true,
            Self::Private => matches!(kind, Some(ChatType::Private | ChatType::Secret)),
            Self::Group => matches!(
                kind,
                Some(ChatType::BasicGroup | ChatType::Supergroup { is_channel: false })
            ),
            Self::Channel => matches!(kind, Some(ChatType::Supergroup { is_channel: true })),
        }
    }
}

/// Matching style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchMode {
    /// Match a normalized substring.
    Literal,
    /// Match a complete normalized word or phrase.
    WholeWord,
    /// Case-insensitive Rust regular expression over the original text.
    Regex,
}

/// Portable keyword definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadarRule {
    /// Search term or regex, also used as the hit label.
    pub keyword: String,
    /// Matching mode.
    pub mode: MatchMode,
    /// Allowed chat scope.
    pub scope: Scope,
}

/// Invalid keyword configuration.
#[derive(Debug, Error)]
pub enum RadarError {
    /// No useful term could be derived from the rule or the limits were exceeded.
    #[error("invalid radar rule or too many rules")]
    InvalidRule,
    /// The supplied regex did not compile.
    #[error(transparent)]
    Regex(#[from] regex::Error),
}

enum Matcher {
    Literal(String),
    WholeWord(String),
    Regex(Regex),
}

/// A compiled set of keyword rules.
#[derive(Default)]
pub struct Radar(Vec<(RadarRule, Matcher)>);
impl Radar {
    /// Compile at most 128 rules. Regex execution is bounded by the Rust regex engine.
    pub fn compile(rules: Vec<RadarRule>) -> Result<Self, RadarError> {
        if rules.len() > 128 {
            return Err(RadarError::InvalidRule);
        }
        let mut compiled = Vec::with_capacity(rules.len());
        for rule in rules {
            if rule.keyword.trim().is_empty() || rule.keyword.len() > 1024 {
                return Err(RadarError::InvalidRule);
            }
            let matcher = match rule.mode {
                MatchMode::Literal => Matcher::Literal(compact(&rule.keyword)),
                MatchMode::WholeWord => Matcher::WholeWord(words(&rule.keyword)),
                MatchMode::Regex => Matcher::Regex(
                    RegexBuilder::new(&rule.keyword)
                        .case_insensitive(true)
                        .size_limit(1024 * 1024)
                        .build()?,
                ),
            };
            if matches!(&matcher, Matcher::Literal(s) | Matcher::WholeWord(s) if s.trim().is_empty())
            {
                return Err(RadarError::InvalidRule);
            }
            compiled.push((rule, matcher));
        }
        Ok(Self(compiled))
    }

    /// Find matching configured labels for an incoming message.
    pub fn matches(&self, text: &str, kind: Option<ChatType>) -> Vec<&str> {
        if self.0.is_empty() || text.is_empty() {
            return Vec::new();
        }
        let end = text
            .char_indices()
            .nth(8192)
            .map_or(text.len(), |(index, _)| index);
        let text = &text[..end];
        let compact = compact(text);
        let tokens = words(text);
        self.0
            .iter()
            .filter(|(rule, _)| rule.scope.includes(kind))
            .filter_map(|(rule, matcher)| {
                let matched = match matcher {
                    Matcher::Literal(s) => compact.contains(s),
                    Matcher::WholeWord(s) => tokens.contains(s),
                    Matcher::Regex(re) => re.is_match(text),
                };
                matched.then_some(rule.keyword.as_str())
            })
            .collect()
    }
}

fn skeleton(c: char) -> char {
    match c {
        'а' | '@' => 'a',
        'е' | 'ё' | '3' => 'e',
        'о' | '0' => 'o',
        'р' => 'p',
        'с' => 'c',
        'у' => 'y',
        'х' => 'x',
        'к' => 'k',
        'м' => 'm',
        'т' => 't',
        'н' => 'h',
        'в' => 'b',
        'і' => 'i',
        'ј' => 'j',
        'ѕ' => 's',
        '1' => 'l',
        _ => c,
    }
}
fn compact(s: &str) -> String {
    s.nfkd()
        .filter(|&c| !is_combining_mark(c) && (c.is_alphanumeric() || c == '@'))
        .flat_map(char::to_lowercase)
        .map(skeleton)
        .collect()
}
fn words(s: &str) -> String {
    let normalized: String = s.nfkd().filter(|&c| !is_combining_mark(c)).collect();
    let mut result = String::from(" ");
    for token in normalized
        .split(|c: char| !(c.is_alphanumeric() || c == '@'))
        .filter(|s| !s.is_empty())
    {
        result.extend(token.chars().flat_map(char::to_lowercase).map(skeleton));
        result.push(' ');
    }
    result
}
