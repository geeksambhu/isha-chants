use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub album: String,
    pub version: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub source_url: Option<String>,
    /// Explicit evidence required before downloading or exposing a source.
    pub permission: Permission,
    pub sha256: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Permission {
    Unverified,
    PersonalDownload { evidence_url: String },
    PersonalStream { evidence_url: String },
    LocalImport { attestation: String },
}

pub fn stable_id(source_identity: &str) -> String {
    Sha256::digest(source_identity.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..24]
        .to_owned()
}

pub fn normalize(input: &str) -> String {
    input
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, PartialEq)]
pub enum Match<'a> {
    Found(&'a str),
    Ambiguous(Vec<&'a str>),
    Unknown,
}

fn similarity(a: &str, b: &str) -> f64 {
    let a_tokens: BTreeSet<_> = a.split_whitespace().collect();
    let b_tokens: BTreeSet<_> = b.split_whitespace().collect();
    let union = a_tokens.union(&b_tokens).count();
    let token_score = if union == 0 {
        0.0
    } else {
        a_tokens.intersection(&b_tokens).count() as f64 / union as f64
    };
    0.8 * strsim::normalized_levenshtein(a, b) + 0.2 * token_score
}

/// Alexa entity resolution is preferred. If Alexa returns several candidates,
/// an exact local alias may disambiguate a spoken title; otherwise ask a question.
pub fn resolve<'a>(tracks: &'a [Track], entity_ids: &[&str], spoken: &str) -> Match<'a> {
    let resolved: BTreeSet<_> = tracks
        .iter()
        .filter(|t| entity_ids.contains(&t.id.as_str()))
        .map(|t| t.id.as_str())
        .collect();
    if resolved.len() == 1 {
        return Match::Found(resolved.into_iter().next().unwrap());
    }
    if resolved.len() > 1 {
        let spoken = normalize(spoken);
        let exact: Vec<_> = tracks
            .iter()
            .filter(|track| resolved.contains(track.id.as_str()))
            .filter(|track| {
                std::iter::once(track.title.as_str())
                    .chain(track.aliases.iter().map(String::as_str))
                    .any(|name| normalize(name) == spoken)
            })
            .map(|track| track.id.as_str())
            .collect();
        if exact.len() == 1 {
            return Match::Found(exact[0]);
        }
        return Match::Ambiguous(resolved.into_iter().collect());
    }
    let spoken = normalize(spoken);
    if spoken.is_empty() || spoken.len() > 256 {
        return Match::Unknown;
    }
    let mut scores: Vec<_> = tracks
        .iter()
        .map(|track| {
            let canonical = if track.version.is_empty() {
                track.title.clone()
            } else {
                format!("{} {}", track.title, track.version)
            };
            let score = std::iter::once(&canonical)
                .chain(track.aliases.iter())
                .map(|name| similarity(&spoken, &normalize(name)))
                .fold(0.0_f64, f64::max);
            (track.id.as_str(), score)
        })
        .collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let Some(best) = scores.first() else {
        return Match::Unknown;
    };
    if best.1 < 0.78 {
        return Match::Unknown;
    }
    let candidates: Vec<_> = scores
        .iter()
        .filter(|s| best.1 - s.1 < 0.08)
        .map(|s| s.0)
        .collect();
    if candidates.len() > 1 {
        Match::Ambiguous(candidates)
    } else {
        Match::Found(best.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(id: &str, version: &str) -> Track {
        Track {
            id: id.into(),
            title: "Nirvana Shatakam".into(),
            album: "Vairagya".into(),
            version: version.into(),
            aliases: vec![],
            source_url: None,
            permission: Permission::Unverified,
            sha256: None,
            duration_ms: None,
        }
    }
    #[test]
    fn versions_and_entity_resolution() {
        let tracks = [track("original", ""), track("reprise", "Reprise")];
        assert_eq!(
            resolve(&tracks, &[], "nirvana shatakam reprise"),
            Match::Found("reprise")
        );
        assert_eq!(
            resolve(&tracks, &["original"], "unrecognized"),
            Match::Found("original")
        );
        assert!(matches!(
            resolve(&tracks, &["original", "reprise"], "nirvana"),
            Match::Ambiguous(_)
        ));
        assert_eq!(
            resolve(&tracks, &[], "play something completely different"),
            Match::Unknown
        );
    }
    #[test]
    fn unicode_and_ambiguity() {
        assert_eq!(normalize("  ŚHAMBHO—chant! "), "shambho chant");
        let tracks = [track("a", ""), track("b", "")];
        assert!(matches!(
            resolve(&tracks, &[], "Nirvana Shatakam"),
            Match::Ambiguous(_)
        ));
    }

    #[test]
    fn exact_alias_breaks_alexa_phonetic_tie() {
        let mut shambho = track("shambho", "Reprise");
        shambho.title = "Shambho".into();
        shambho.aliases = vec!["shambho".into(), "shambo".into()];
        let mut shiva_shambho = track("shiva-shambho", "Reprise");
        shiva_shambho.title = "Shiva Shambho".into();
        shiva_shambho.aliases = vec!["shiva shambho".into()];
        let tracks = [shambho, shiva_shambho];
        assert_eq!(
            resolve(&tracks, &["shambho", "shiva-shambho"], "shambho"),
            Match::Found("shambho")
        );
        assert!(matches!(
            resolve(&tracks, &["shambho", "shiva-shambho"], "play shambho"),
            Match::Ambiguous(_)
        ));
    }
}
