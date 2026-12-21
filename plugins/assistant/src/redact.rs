//! Removes secrets from text before it leaves the server (tool results sent to the AI provider).

use std::sync::OnceLock;

use regex::Regex;

const MASK: &str = "[redacted]";

fn patterns() -> &'static [(Regex, &'static str)] {
    static P: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            // Authorization headers
            (r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}", "$1 [redacted]"),
            // JWT
            (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", MASK),
            // provider keys (sk-…, sk-ant-…, ghp_…, xox…)
            (r"\b(sk|rk|pk)-[A-Za-z0-9_-]{16,}", MASK),
            (r"\b(ghp|gho|ghs|github_pat|glpat|xox[abprs])[-_][A-Za-z0-9_-]{16,}", MASK),
            // key=value and "key": "value" for secret-sounding names
            (
                r#"(?i)("?[a-z0-9_.-]*(password|passwd|secret|token|api_?key|apikey|access_key|private_key|cookie|session_?id|signature|sig|auth)[a-z0-9_.-]*"?\s*[:=]\s*"?)[^"\s&,;}]{4,}"#,
                "${1}[redacted]",
            ),
            // credentials in URLs (scheme://user:pass@host)
            (r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@", "${1}[redacted]@"),
        ]
        .into_iter()
        .map(|(p, r)| (Regex::new(p).expect("redaction pattern"), r))
        .collect()
    })
}

pub fn redact(text: &str) -> String {
    let mut out = text.to_owned();
    for (re, replacement) in patterns() {
        if re.is_match(&out) {
            out = re.replace_all(&out, *replacement).into_owned();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn removes_common_secrets() {
        let r = redact("Authorization: Bearer abcdefghijklmnop12345");
        assert!(!r.contains("abcdefghijklmnop"), "{r}");
        let r = redact(r#"{"password":"hunter22","user":"jan"}"#);
        assert!(r.contains("jan") && !r.contains("hunter22"), "{r}");
        let r = redact("GET /api?token=deadbeefcafe1234&x=1");
        assert!(!r.contains("deadbeef") && r.contains("x=1"), "{r}");
        let r = redact("mysql://kinovna:s3cretpw@127.0.0.1:3306/kinovna");
        assert!(!r.contains("s3cretpw") && r.contains("127.0.0.1"), "{r}");
        let r = redact("key sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUV");
        assert!(!r.contains("ABCDEFGHIJ"), "{r}");
    }

    #[test]
    fn keeps_ordinary_text() {
        let text = "scan finished: 12 files in /mnt/media/Movies, item 0193a1b2-7c3d-7e4f-8a9b-0c1d2e3f4a5b";
        assert_eq!(redact(text), text);
    }
}
