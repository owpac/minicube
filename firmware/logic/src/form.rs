//! Decode of `application/x-www-form-urlencoded` text: the body of a
//! form, or the query of a URI.

/// Gives the pairs of a form, in their order. A pair without `=` has
/// an empty value. Gives `None` if a percent sequence is not correct
/// or if a value is not UTF-8.
pub fn parse(text: &str) -> Option<Vec<(String, String)>> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(name)?, decode(value)?))
        })
        .collect()
}

/// Gives the value of the first pair with this name.
pub fn value<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find_map(|(key, value)| (key == name).then_some(value.as_str()))
}

/// Gives the query of a URI: the text after `?`, or an empty text.
pub fn query(uri: &str) -> &str {
    uri.split_once('?').map_or("", |(_, query)| query)
}

/// Decodes `+` and the percent sequences.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut input = text.bytes();
    while let Some(byte) = input.next() {
        match byte {
            b'+' => bytes.push(b' '),
            b'%' => {
                let high = hex(input.next()?)?;
                let low = hex(input.next()?)?;
                bytes.push(high << 4 | low);
            }
            other => bytes.push(other),
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_pairs_of_a_form() {
        let pairs = parse("ssid=My+Network&password=p%40ss%26word%3D1&empty=&flag").unwrap();
        assert_eq!(value(&pairs, "ssid"), Some("My Network"));
        assert_eq!(value(&pairs, "password"), Some("p@ss&word=1"));
        assert_eq!(value(&pairs, "empty"), Some(""));
        assert_eq!(value(&pairs, "flag"), Some(""));
        assert_eq!(value(&pairs, "missing"), None);
    }

    #[test]
    fn decodes_utf8_and_refuses_bad_sequences() {
        let pairs = parse("name=caf%C3%A9").unwrap();
        assert_eq!(value(&pairs, "name"), Some("café"));
        assert_eq!(parse("name=%4"), None);
        assert_eq!(parse("name=%zz"), None);
        assert_eq!(parse("name=%FF"), None);
    }

    #[test]
    fn gives_the_query_of_a_uri() {
        assert_eq!(query("/config?confirm=yes&a=1"), "confirm=yes&a=1");
        assert_eq!(query("/config"), "");
        assert_eq!(parse("").unwrap(), Vec::new());
    }
}
