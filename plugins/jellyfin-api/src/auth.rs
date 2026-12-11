//! Jellyfin client identification and token: `Authorization: MediaBrowser Client="…",
//! Device="…", DeviceId="…", Version="…", Token="…"` (also `X-Emby-Authorization`), the token
//! also in `X-Emby-Token`, `X-MediaBrowser-Token` or the `api_key` / `ApiKey` query.

use std::collections::HashMap;

use axum::http::HeaderMap;

/// Client that sends the request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClientInfo {
    pub client: String,
    pub device: String,
    pub device_id: String,
    pub version: String,
    pub token: Option<String>,
}

impl ClientInfo {
    pub fn from_request(headers: &HeaderMap, query: &HashMap<String, String>) -> Self {
        let mut info = ["authorization", "x-emby-authorization"]
            .iter()
            .filter_map(|name| headers.get(*name)?.to_str().ok())
            .find_map(parse_header)
            .unwrap_or_default();
        if info.token.is_none() {
            info.token = ["x-emby-token", "x-mediabrowser-token"]
                .iter()
                .filter_map(|name| headers.get(*name)?.to_str().ok())
                .map(str::to_owned)
                .next()
                .or_else(|| {
                    query
                        .get("api_key")
                        .or_else(|| query.get("apikey"))
                        .cloned()
                });
        }
        info.token = info.token.filter(|t| !t.is_empty());
        info
    }

    /// Kinovna device platform by the client name (Kinovna only lists it with the device).
    pub fn platform(&self) -> &'static str {
        let name = format!("{} {}", self.client, self.device).to_lowercase();
        if name.contains("android tv") || name.contains("androidtv") || name.contains("shield") {
            "androidtv"
        } else if name.contains("android") || name.contains("findroid") {
            "android"
        } else if name.contains("tvos") || name.contains("apple tv") {
            "tvos"
        } else if name.contains("ios")
            || name.contains("iphone")
            || name.contains("ipad")
            || name.contains("swiftfin")
            || name.contains("infuse")
        {
            "ios"
        } else if name.contains("webos") {
            "webos"
        } else if name.contains("tizen") || name.contains("samsung") {
            "tizen"
        } else if name.contains("windows") {
            "windows"
        } else if name.contains("mac") {
            "macos"
        } else if name.contains("kodi") || name.contains("linux") {
            "linux"
        } else {
            "web"
        }
    }

    /// Device name in Kinovna (`Infuse – iPhone`).
    pub fn device_name(&self) -> String {
        match (self.client.is_empty(), self.device.is_empty()) {
            (false, false) => format!("{} – {}", self.client, self.device),
            (false, true) => self.client.clone(),
            (true, false) => self.device.clone(),
            (true, true) => "Jellyfin app".into(),
        }
    }
}

/// `MediaBrowser Client="Infuse", Device="iPhone", Token="…"` (also `Emby …`).
fn parse_header(value: &str) -> Option<ClientInfo> {
    let value = value.trim();
    let (scheme, rest) = value.split_once(' ')?;
    if !matches!(scheme.to_lowercase().as_str(), "mediabrowser" | "emby") {
        return None;
    }
    let mut info = ClientInfo::default();
    for part in split_params(rest) {
        let Some((key, val)) = part.split_once('=') else {
            continue;
        };
        let val = decode(val.trim().trim_matches('"'));
        match key.trim().to_lowercase().as_str() {
            "client" => info.client = val,
            "device" => info.device = val,
            "deviceid" => info.device_id = val,
            "version" => info.version = val,
            "token" => info.token = Some(val),
            _ => {}
        }
    }
    Some(info)
}

/// Splits `a="x, y", b="z"` by commas outside quotes.
fn split_params(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Clients URL-encode the values (`Infuse%20Direct`).
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_browser_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            r#"MediaBrowser Client="Infuse%20Direct", Device="iPhone, 15", DeviceId="abc", Version="8.0", Token="t1""#
                .parse()
                .unwrap(),
        );
        let info = ClientInfo::from_request(&headers, &HashMap::new());
        assert_eq!(info.client, "Infuse Direct");
        assert_eq!(info.device, "iPhone, 15");
        assert_eq!(info.device_id, "abc");
        assert_eq!(info.token.as_deref(), Some("t1"));
        assert_eq!(info.platform(), "ios");
    }

    #[test]
    fn token_from_query_or_header() {
        let mut query = HashMap::new();
        query.insert("api_key".to_owned(), "q".to_owned());
        assert_eq!(
            ClientInfo::from_request(&HeaderMap::new(), &query)
                .token
                .as_deref(),
            Some("q")
        );
        let mut headers = HeaderMap::new();
        headers.insert("x-emby-token", "h".parse().unwrap());
        assert_eq!(
            ClientInfo::from_request(&headers, &query).token.as_deref(),
            Some("h")
        );
    }
}
