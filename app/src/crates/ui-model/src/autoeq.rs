//! In-app AutoEq catalog parser and search over `jaakkopasanen/AutoEq`
//! (`results/INDEX.md` + `ParametricEQ.txt` Equalizer APO profiles).
//!
//! No networking here: pure parsing, URL construction, and fuzzy ranking
//! tested with `cargo test -p ui-model`.

/// Official AutoEq `results/INDEX.md` URL on GitHub.
pub const AUTOEQ_INDEX_URL: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";
const AUTOEQ_RESULTS_BASE: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";

/// A single headphone/IEM measurement profile listed in `AutoEq/results/INDEX.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoEqEntry {
    pub model: String,
    pub source: String,
    pub rel_path: String,
    pub parametric_url: String,
}

/// Parses `jaakkopasanen/AutoEq`'s `results/INDEX.md` markdown bullets into
/// [`AutoEqEntry`] items.
///
/// Expected format:
/// `- [1MORE SonoFlow](./oratory1990/over-ear/1MORE%20SonoFlow) by oratory1990`
pub fn parse_autoeq_index(markdown: &str) -> Vec<AutoEqEntry> {
    let mut out = Vec::new();
    for raw in markdown.lines() {
        let trimmed = raw.trim();
        let Some(rest) = trimmed.strip_prefix("- [") else {
            continue;
        };
        let Some((model, after_model)) = rest.split_once("](./") else {
            continue;
        };
        let Some((rel_path, after_path)) = after_model.split_once(')') else {
            continue;
        };
        let model = model.trim();
        let rel_path = rel_path.trim().trim_start_matches("./").trim_end_matches('/');
        if model.is_empty() || rel_path.is_empty() {
            continue;
        }
        let leaf = rel_path.rsplit('/').next().unwrap_or(rel_path);
        if leaf.is_empty() {
            continue;
        }
        let source = after_path.trim().strip_prefix("by ").unwrap_or(after_path.trim()).trim();
        let parametric_url = format!("{AUTOEQ_RESULTS_BASE}{rel_path}/{leaf}%20ParametricEQ.txt");
        out.push(AutoEqEntry {
            model: model.to_owned(),
            source: source.to_owned(),
            rel_path: rel_path.to_owned(),
            parametric_url,
        });
    }
    out
}

/// Strips KikuLink profile / transport suffixes (e.g. `"WH-1000XM5 | SBC XQ"`)
/// into a clean headphone model query for AutoEq search.
pub fn suggested_autoeq_query(device_name: &str) -> String {
    let base = device_name.split('|').next().unwrap_or(device_name).trim();
    for suffix in ["(LE Audio)", "(Classic)", "[LE Audio]"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            return stripped.trim().to_owned();
        }
    }
    base.to_owned()
}

fn source_rank(source: &str) -> u8 {
    let lower = source.to_ascii_lowercase();
    if lower.starts_with("oratory1990") {
        0
    } else if lower.starts_with("crinacle") {
        1
    } else if lower.starts_with("hypethesonics") {
        2
    } else if lower.starts_with("rtings") {
        3
    } else if lower.starts_with("innerfidelity") {
        4
    } else {
        5
    }
}

/// Fuzzy multi-token search across `model` and `source`, ranked by exactness
/// then preferred measurement source (`oratory1990`, `crinacle`, etc.).
pub fn search_autoeq<'a>(entries: &'a [AutoEqEntry], query: &str, limit: usize) -> Vec<&'a AutoEqEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let query_lower = query.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    type MatchKey<'a> = (u8, u8, usize, &'a str);
    let mut matches: Vec<(MatchKey<'_>, &'a AutoEqEntry)> = entries
        .iter()
        .filter_map(|e| {
            let model_lower = e.model.to_ascii_lowercase();
            let source_lower = e.source.to_ascii_lowercase();
            if !tokens.iter().all(|tok| model_lower.contains(tok) || source_lower.contains(tok)) {
                return None;
            }
            let exact = if tokens.is_empty() {
                1
            } else if model_lower == query_lower {
                0
            } else if model_lower.starts_with(&query_lower) {
                1
            } else if tokens.iter().all(|tok| model_lower.contains(tok)) {
                2
            } else {
                3
            };
            Some(((exact, source_rank(&e.source), e.model.len(), e.model.as_str()), e))
        })
        .collect();
    matches.sort_by_key(|(k, _)| *k);
    matches.into_iter().take(limit).map(|(_, e)| e).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_INDEX: &str = "\
# Index
- [Sony WH-1000XM5](./oratory1990/over-ear/Sony%20WH-1000XM5) by oratory1990
- [Sony WH-1000XM5](./Rtings/HMS%20II.3%20over-ear/Sony%20WH-1000XM5) by Rtings on HMS II.3
- [Sony WH-1000XM4](./crinacle/GRAS%2043AG-7%20over-ear/Sony%20WH-1000XM4) by crinacle on GRAS 43AG-7
- [1MORE SonoFlow](./oratory1990/over-ear/1MORE%20SonoFlow) by oratory1990
- [Moondrop Chu 2](./HypetheSonics/GRAS%20RA0045%20in-ear/Moondrop%20Chu%202) by HypetheSonics on GRAS RA0045
";

    #[test]
    fn parses_autoeq_index_and_builds_parametric_url() {
        let parsed = parse_autoeq_index(SAMPLE_INDEX);
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[0].model, "Sony WH-1000XM5");
        assert_eq!(parsed[0].source, "oratory1990");
        assert_eq!(
            parsed[0].parametric_url,
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/Sony%20WH-1000XM5/Sony%20WH-1000XM5%20ParametricEQ.txt"
        );
        assert_eq!(
            parsed[3].parametric_url,
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/1MORE%20SonoFlow/1MORE%20SonoFlow%20ParametricEQ.txt"
        );
    }

    #[test]
    fn search_ranks_exact_model_and_preferred_source_first() {
        let parsed = parse_autoeq_index(SAMPLE_INDEX);
        let hits = search_autoeq(&parsed, "sony xm5", 5);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].source, "oratory1990");
        assert_eq!(hits[1].source, "Rtings on HMS II.3");
        let chu = search_autoeq(&parsed, "chu", 5);
        assert_eq!(chu.len(), 1);
        assert_eq!(chu[0].model, "Moondrop Chu 2");
    }

    #[test]
    fn suggested_query_strips_profile_codec_suffix() {
        assert_eq!(suggested_autoeq_query("WH-1000XM5 | SBC XQ"), "WH-1000XM5");
        assert_eq!(suggested_autoeq_query("Moondrop Space Travel (LE Audio)"), "Moondrop Space Travel");
    }
}
