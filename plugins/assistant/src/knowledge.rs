//! Product documentation embedded in the binary (`knowledge/*.md`, built by
//! `scripts/sync-knowledge.mjs`) with BM25 search over heading sections.

use std::collections::HashMap;
use std::sync::OnceLock;

const DOCS: &[(&str, &str)] = &[
    ("server", include_str!("../knowledge/server.md")),
    ("clients", include_str!("../knowledge/clients.md")),
    (
        "plugins-overview",
        include_str!("../knowledge/plugins-overview.md"),
    ),
    (
        "plugin-system",
        include_str!("../knowledge/plugin-system.md"),
    ),
    (
        "extensibility",
        include_str!("../knowledge/extensibility.md"),
    ),
    ("decisions", include_str!("../knowledge/decisions.md")),
    ("api", include_str!("../knowledge/api.md")),
    ("catalog", include_str!("../knowledge/catalog.md")),
    ("web-ui", include_str!("../knowledge/web-ui.md")),
];

/// Longest section; longer ones are split by paragraphs.
const CHUNK_MAX: usize = 2400;
const K1: f64 = 1.2;
const B: f64 = 0.75;

#[derive(Debug)]
pub struct Chunk {
    pub doc: &'static str,
    /// Heading path (`Plugin system › Protocol › Host API`).
    pub heading: String,
    pub text: String,
    terms: HashMap<String, u32>,
    len: u32,
}

pub struct Index {
    chunks: Vec<Chunk>,
    /// Term → number of chunks with it.
    df: HashMap<String, u32>,
    avg_len: f64,
}

/// Lowercase words without diacritics (Czech and Slovak questions against English docs still
/// match product names, settings keys and paths).
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        let c = fold(c);
        if c.is_alphanumeric() || c == '_' {
            word.extend(c.to_lowercase());
        } else if !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out.retain(|w| w.len() > 1 && !STOP.contains(&w.as_str()));
    out
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "are", "is", "in", "of", "to", "on", "or",
    "it", "be", "as", "by", "an", "at", "if", "not", "a", "jak", "je", "co", "na", "se", "to", "v",
    "ve", "do", "za", "proc", "kde", "mi", "mam",
];

fn fold(c: char) -> char {
    match c {
        'á' | 'ä' => 'a',
        'č' => 'c',
        'ď' => 'd',
        'é' | 'ě' => 'e',
        'í' => 'i',
        'ľ' | 'ĺ' => 'l',
        'ň' => 'n',
        'ó' | 'ô' | 'ö' => 'o',
        'ř' | 'ŕ' => 'r',
        'š' => 's',
        'ť' => 't',
        'ú' | 'ů' | 'ü' => 'u',
        'ý' => 'y',
        'ž' => 'z',
        'Á' | 'Ä' => 'A',
        'Č' => 'C',
        'Ď' => 'D',
        'É' | 'Ě' => 'E',
        'Í' => 'I',
        'Ň' => 'N',
        'Ó' => 'O',
        'Ř' => 'R',
        'Š' => 'S',
        'Ť' => 'T',
        'Ú' | 'Ů' => 'U',
        'Ý' => 'Y',
        'Ž' => 'Z',
        other => other,
    }
}

/// Sections by `#`–`###` headings; long ones split by paragraphs.
fn split(doc: &'static str, text: &'static str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut body = String::new();
    let flush = |path: &[String], body: &mut String, chunks: &mut Vec<Chunk>| {
        let text = body.trim();
        if !text.is_empty() {
            let heading = path.join(" › ");
            let mut part = String::new();
            for para in text.split("\n\n") {
                if !part.is_empty() && part.len() + para.len() > CHUNK_MAX {
                    chunks.push(Chunk::new(doc, heading.clone(), std::mem::take(&mut part)));
                }
                if !part.is_empty() {
                    part.push_str("\n\n");
                }
                part.push_str(para);
            }
            if !part.is_empty() {
                chunks.push(Chunk::new(doc, heading, part));
            }
        }
        body.clear();
    };
    let mut in_code = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
        }
        let level = if in_code {
            0
        } else {
            line.chars().take_while(|c| *c == '#').count()
        };
        if (1..=3).contains(&level) && line.chars().nth(level) == Some(' ') {
            flush(&path, &mut body, &mut chunks);
            path.truncate(level - 1);
            path.push(line[level..].trim().to_owned());
        } else if !line.starts_with("<!--") {
            body.push_str(line);
            body.push('\n');
        }
    }
    flush(&path, &mut body, &mut chunks);
    chunks
}

impl Chunk {
    fn new(doc: &'static str, heading: String, text: String) -> Self {
        let mut terms = HashMap::new();
        // the heading counts twice: it names what the section is about
        let all = tokens(&heading)
            .into_iter()
            .chain(tokens(&heading))
            .chain(tokens(&text));
        let mut len = 0;
        for t in all {
            *terms.entry(t).or_insert(0) += 1;
            len += 1;
        }
        Self {
            doc,
            heading,
            text,
            terms,
            len,
        }
    }
}

impl Index {
    pub fn build(docs: &[(&'static str, &'static str)]) -> Self {
        let chunks: Vec<Chunk> = docs.iter().flat_map(|(d, t)| split(d, t)).collect();
        let mut df = HashMap::new();
        for c in &chunks {
            for t in c.terms.keys() {
                *df.entry(t.clone()).or_insert(0) += 1;
            }
        }
        let avg_len = chunks.iter().map(|c| c.len as f64).sum::<f64>() / chunks.len().max(1) as f64;
        Self {
            chunks,
            df,
            avg_len,
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<&Chunk> {
        let n = self.chunks.len() as f64;
        let mut query = tokens(query);
        query.sort();
        query.dedup();
        let mut scored: Vec<(f64, &Chunk)> = self
            .chunks
            .iter()
            .filter_map(|c| {
                let score: f64 = query
                    .iter()
                    .filter_map(|q| {
                        let tf = *c.terms.get(q)? as f64;
                        let df = *self.df.get(q)? as f64;
                        let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
                        Some(
                            idf * tf * (K1 + 1.0)
                                / (tf + K1 * (1.0 - B + B * c.len as f64 / self.avg_len)),
                        )
                    })
                    .sum();
                (score > 0.0).then_some((score, c))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().take(limit).map(|(_, c)| c).collect()
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }
}

pub fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| Index::build(DOCS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_fold_diacritics_and_drop_stop_words() {
        assert_eq!(tokens("Proč se nepřehrává HLS?"), vec!["neprehrava", "hls"]);
        assert_eq!(
            tokens("plugin.svsub.token"),
            vec!["plugin", "svsub", "token"]
        );
    }

    #[test]
    fn finds_sections_by_heading_and_body() {
        let docs: &[(&str, &str)] = &[(
            "t",
            "# Guide\n\n## Playback\n\nDirect play and HLS remux.\n\n## Plugins\n\nPlugins run as processes over JSON-RPC.\n",
        )];
        let index = Index::build(docs);
        let hits = index.search("hls přehrávání", 5);
        assert_eq!(hits[0].heading, "Guide › Playback");
        assert_eq!(index.search("json-rpc", 5)[0].heading, "Guide › Plugins");
        assert!(index.search("nothing-like-this", 5).is_empty());
    }

    #[test]
    fn embedded_docs_are_indexed() {
        let index = index();
        assert!(index.len() > 100);
        assert!(!index.search("plugin protocol host api", 3).is_empty());
    }
}
