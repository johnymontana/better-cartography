//! Redaction of the fault server's request log, applied when a request is
//! captured so that a raw credential is never stored, printed or compared.
//!
//! Three rules apply:
//!
//! - credential headers (`Authorization`, `Proxy-Authorization`, `Cookie`,
//!   `Set-Cookie`, `X-Api-Key`) and any header whose name contains `key`,
//!   `token`, `secret`, `signature` or `password` keep their name, but their
//!   value becomes [`REDACTED`];
//! - a query parameter whose name contains one of those words keeps its name,
//!   but its value becomes [`REDACTED`];
//! - a value registered as a secret is replaced anywhere it appears, raw or
//!   percent-encoded, in the path, the query or a header value.
use std::collections::BTreeMap;

/// What replaces a credential in the log.
pub const REDACTED: &str = "<redacted>";

const CREDENTIAL_HEADERS: [&str; 5] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
];

/// Whether a header or query parameter name carries a credential by name.
fn credential_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    CREDENTIAL_HEADERS.contains(&name.as_str())
        || ["key", "token", "secret", "signature", "password"]
            .iter()
            .any(|word| name.contains(word))
}

/// Redact `headers` in place: credential headers lose their value, and every
/// other value has the registered `secrets` replaced.
pub fn redact_headers(headers: &mut BTreeMap<String, String>, secrets: &[String]) {
    for (name, value) in headers.iter_mut() {
        if credential_name(name) {
            *value = REDACTED.into();
        } else {
            *value = replace_secrets(value, secrets);
        }
    }
}

/// `route` (a path with an optional query) with registered `secrets`
/// replaced and the values of credential-named query parameters redacted.
pub fn redact_url(route: &str, secrets: &[String]) -> String {
    let replaced = replace_secrets(route, secrets);
    let Some((path, query)) = replaced.split_once('?') else {
        return replaced;
    };
    let (query, fragment) = match query.split_once('#') {
        Some((query, fragment)) => (query, Some(fragment)),
        None => (query, None),
    };
    let query = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, _)) if credential_name(&percent_decode(name)) => {
                format!("{name}={REDACTED}")
            }
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&");
    match fragment {
        Some(fragment) => format!("{path}?{query}#{fragment}"),
        None => format!("{path}?{query}"),
    }
}

/// Panic if any of `secrets` (raw or percent-encoded) occurs in `haystack`.
/// The message names the secret by its position and length; neither the
/// secret nor the text that holds it is printed.
pub fn assert_absent(haystack: &str, secrets: &[&str]) {
    if let Some(index) = leaked(haystack, secrets) {
        panic!(
            "secret #{index} ({} bytes) appears in the checked text; neither is printed",
            secrets[index].len()
        );
    }
}

/// The position in `secrets` of the first one that occurs in `haystack`,
/// raw or percent-encoded. Empty secrets never match.
pub fn leaked(haystack: &str, secrets: &[&str]) -> Option<usize> {
    secrets.iter().position(|secret| {
        !secret.is_empty()
            && encodings(secret)
                .iter()
                .any(|form| haystack.contains(form.as_str()))
    })
}

fn replace_secrets(text: &str, secrets: &[String]) -> String {
    let mut ordered: Vec<&String> = secrets.iter().filter(|s| !s.is_empty()).collect();
    // Longest first, so a secret that contains another is replaced whole.
    ordered.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for secret in ordered {
        for form in encodings(secret) {
            if out.contains(form.as_str()) {
                out = out.replace(form.as_str(), REDACTED);
            }
        }
    }
    out
}

/// The raw secret and its percent-encoded forms (upper- and lower-case hex).
fn encodings(secret: &str) -> Vec<String> {
    let mut forms = vec![secret.to_string()];
    for form in [percent_encode(secret, false), percent_encode(secret, true)] {
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

fn percent_encode(value: &str, lower: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else if lower {
            out.push_str(&format!("%{byte:02x}"));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cr3t/value+1";

    #[test]
    fn credential_headers_lose_their_values_and_others_keep_them() {
        let mut headers = BTreeMap::from([
            ("authorization".to_string(), "Bearer abc".to_string()),
            ("proxy-authorization".to_string(), "Basic xyz".to_string()),
            ("cookie".to_string(), "session=1".to_string()),
            ("x-api-key".to_string(), "k".to_string()),
            ("x-amz-security-token".to_string(), "t".to_string()),
            ("range".to_string(), "bytes=0-1".to_string()),
            ("user-agent".to_string(), format!("client {SECRET}")),
        ]);
        redact_headers(&mut headers, &[SECRET.to_string()]);
        for name in [
            "authorization",
            "proxy-authorization",
            "cookie",
            "x-api-key",
            "x-amz-security-token",
        ] {
            assert_eq!(headers[name], REDACTED, "{name}");
        }
        assert_eq!(headers["range"], "bytes=0-1");
        assert_eq!(headers["user-agent"], format!("client {REDACTED}"));
    }

    #[test]
    fn credential_query_values_and_registered_secrets_are_redacted() {
        let secrets = [SECRET.to_string()];
        let route = "/items?page=2&api_key=abc&X-Amz-Signature=f00&access%5Ftoken=t&limit=5";
        assert_eq!(
            redact_url(route, &secrets),
            "/items?page=2&api_key=<redacted>&X-Amz-Signature=<redacted>\
             &access%5Ftoken=<redacted>&limit=5"
        );
        let encoded = format!("/p/{}/file?q={}", SECRET, percent_encode(SECRET, false));
        let redacted = redact_url(&encoded, &secrets);
        assert_eq!(redacted, "/p/<redacted>/file?q=<redacted>");
        assert_eq!(leaked(&redacted, &[SECRET]), None);
        assert_eq!(redact_url("/plain/path", &secrets), "/plain/path");
    }

    #[test]
    fn longer_secrets_are_replaced_whole() {
        let secrets = ["abc".to_string(), "abcdef".to_string()];
        assert_eq!(
            redact_url("/abcdef/abc", &secrets),
            "/<redacted>/<redacted>"
        );
    }

    #[test]
    fn assert_absent_names_the_secret_without_printing_it() {
        let text = format!("error: GET /x?q={} failed", percent_encode(SECRET, true));
        assert_eq!(leaked(&text, &["other", SECRET]), Some(1));
        let panic = std::panic::catch_unwind(|| assert_absent(&text, &["other", SECRET]))
            .expect_err("a leaked secret panics");
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("secret #1"), "{message}");
        assert!(!message.contains(SECRET) && !message.contains("s3cr3t"));
        assert_absent("nothing here", &[SECRET, ""]);
    }
}
