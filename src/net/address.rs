//! The user name and password inside an address (`https://user:password@host`).
//! One reading of where they are, for the settings (`api::secret_address`),
//! the diagnostics bundle and everything that names an address in a log line
//! or an answer.

use std::ops::Range;

/// Where the login of an address ends, for the text after its `://`. A
/// password typed with a bare `/`, `?` or `#` breaks the address, and that
/// is when a report is written: what follows the colon is then no port, and
/// the login runs to the last `@`.
pub fn login_end(rest: &str) -> Option<usize> {
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    authority.rfind('@').or_else(|| {
        let port = match after_ipv6(authority) {
            Some(after) => after.strip_prefix(':')?,
            None => authority.rsplit_once(':')?.1,
        };
        port.parse::<u16>().is_err().then(|| rest.rfind('@'))?
    })
}

/// What follows a bracketed IPv6 host: nothing or `:port`. The colons inside
/// the brackets are no port.
fn after_ipv6(authority: &str) -> Option<&str> {
    let (host, after) = authority.strip_prefix('[')?.split_once(']')?;
    let host = host.split('%').next()?;
    host.parse::<std::net::Ipv6Addr>().is_ok().then_some(after)
}

/// The place of the login in a text that is one address. `bare` also reads a
/// host typed without a scheme, as the host fields of the settings hold it.
pub fn login(text: &str, bare: bool) -> Option<Range<usize>> {
    let start = text
        .find("://")
        .filter(|&i| is_scheme(text[..i].trim_start()))
        .map(|i| i + 3)
        .or_else(|| bare.then_some(0))?;
    let end = start + login_end(&text[start..])?;
    (end > start).then_some(start..end)
}

fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// An address as a log line or an answer may repeat it: scheme, host, port
/// and path. Without the login, and without the query, which can hold a key.
pub fn public(address: &str) -> String {
    let mut out = address.trim().to_string();
    if let Some(at) = login(&out, true) {
        out.replace_range(at.start..=at.end, "");
    }
    if let Some(end) = out.find(['?', '#']) {
        out.truncate(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::clock::{code_only, rust_sources, without_tests};

    /// A log is read and copied by people who may not know what is in it.
    #[test]
    fn no_log_line_names_an_address_whole() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut whole = Vec::new();
        for path in rust_sources(&root) {
            let src = std::fs::read_to_string(&path).unwrap();
            for (n, line) in code_only(&without_tests(&src)).lines().enumerate() {
                let named = ["url", "host", "broker", "base", "endpoint", "address"]
                    .iter()
                    .flat_map(|field| [format!("{field} = %"), format!("{field} = ?")])
                    .any(|field| line.contains(&field));
                if named && !line.contains("address::public(") {
                    whole.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(
            whole.is_empty(),
            "log crate::net::address::public(..) of an address:\n{}",
            whole.join("\n")
        );
    }

    #[test]
    fn the_login_of_an_address_is_found() {
        for (text, bare, found) in [
            ("http://u:p@h:80/x", false, Some("u:p")),
            (" http://u:p@h", false, Some("u:p")),
            ("mqtt://token@h", false, Some("token")),
            // A password with a bare slash.
            ("http://u:p/q?r#s@h/x", false, Some("u:p/q?r#s")),
            ("u:p@h", true, Some("u:p")),
            ("u:p@h", false, None),
            ("me@example.com", false, None),
            ("mailto:me@example.com", false, None),
            ("see http://u:p@h", false, None),
            ("http://10.0.0.5:8123/@home", true, None),
            ("https://example.com/@home", true, None),
            ("http://[2001:db8::1]:8123/x", true, None),
            ("http://[2001:db8::1]/hook@home", true, None),
            ("[2001:db8::1]", true, None),
            ("http://u:p@[2001:db8::1]/x", true, Some("u:p")),
            // A user name in brackets is no host.
            ("http://[u]:p/q@h", true, Some("[u]:p/q")),
            ("http://@h", true, None),
            ("10.0.0.5", true, None),
            // The host is what the network library reads, not the last part.
            ("http://elsewhere\\@h/x", true, None),
        ] {
            assert_eq!(login(text, bare).map(|at| &text[at]), found, "{text}");
        }
    }

    #[test]
    fn an_address_is_repeated_without_login_and_query() {
        for (text, shown) in [
            ("http://u:p@h:80/x?api_key=k#f", "http://h:80/x"),
            ("u:p@10.0.0.5", "10.0.0.5"),
            ("http://u:p?q@h/x", "http://h/x"),
            ("http://10.0.0.5:9090", "http://10.0.0.5:9090"),
        ] {
            assert_eq!(public(text), shown);
        }
    }
}
