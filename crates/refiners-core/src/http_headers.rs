use std::collections::HashSet;
use std::fmt;

pub const MAX_SESSION_HEADERS: usize = 16;
pub const MAX_HEADER_NAME_BYTES: usize = 128;
pub const MAX_HEADER_VALUE_BYTES: usize = 4096;
pub const MAX_HEADER_TOTAL_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderError {
    pub message: String,
}

impl fmt::Display for HeaderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for HeaderError {}

pub fn parse_session_headers(input: &str) -> Result<Vec<(String, String)>, HeaderError> {
    if input.contains('\r') {
        return Err(error(
            "headers must use LF line endings without CR characters",
        ));
    }
    if input.len() > MAX_HEADER_TOTAL_BYTES {
        return Err(error(format!(
            "headers exceed the {MAX_HEADER_TOTAL_BYTES} byte input cap"
        )));
    }

    let mut headers = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0usize;
    for (index, line) in input.lines().enumerate() {
        let line_number = index + 1;
        if line.trim().is_empty() {
            continue;
        }
        if headers.len() == MAX_SESSION_HEADERS {
            return Err(error(format!(
                "at most {MAX_SESSION_HEADERS} headers are allowed"
            )));
        }
        let (name, raw_value) = line
            .split_once(':')
            .ok_or_else(|| error(format!("line {line_number}: expected 'Name: value'")))?;
        if name.is_empty() || name.len() > MAX_HEADER_NAME_BYTES {
            return Err(error(format!(
                "line {line_number}: header name must contain 1..={MAX_HEADER_NAME_BYTES} bytes"
            )));
        }
        if !name.bytes().all(is_header_name_byte) {
            return Err(error(format!(
                "line {line_number}: header name contains an invalid character"
            )));
        }
        let value = raw_value.trim_matches([' ', '\t']);
        if value.len() > MAX_HEADER_VALUE_BYTES {
            return Err(error(format!(
                "line {line_number}: header value exceeds the {MAX_HEADER_VALUE_BYTES} byte cap"
            )));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(error(format!(
                "line {line_number}: header value contains a control character"
            )));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(error(format!(
                "line {line_number}: duplicate header name {name:?}"
            )));
        }
        total += name.len() + value.len();
        if total > MAX_HEADER_TOTAL_BYTES {
            return Err(error(format!(
                "headers exceed the {MAX_HEADER_TOTAL_BYTES} byte total cap"
            )));
        }
        headers.push((name.to_string(), value.to_string()));
    }
    validate_session_headers(&headers)?;
    Ok(headers)
}

pub fn validate_session_headers(headers: &[(String, String)]) -> Result<(), HeaderError> {
    if headers.len() > MAX_SESSION_HEADERS {
        return Err(error(format!(
            "at most {MAX_SESSION_HEADERS} headers are allowed"
        )));
    }
    let mut names = HashSet::new();
    let mut total = 0usize;
    for (name, value) in headers {
        if name.is_empty() || name.len() > MAX_HEADER_NAME_BYTES {
            return Err(error(format!(
                "header name must contain 1..={MAX_HEADER_NAME_BYTES} bytes"
            )));
        }
        if !name.bytes().all(is_header_name_byte) {
            return Err(error(format!(
                "header name {name:?} contains an invalid character"
            )));
        }
        if value.len() > MAX_HEADER_VALUE_BYTES {
            return Err(error(format!(
                "header {name:?} exceeds the {MAX_HEADER_VALUE_BYTES} byte value cap"
            )));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(error(format!(
                "header {name:?} contains a control character in its value"
            )));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(error(format!("duplicate header name {name:?}")));
        }
        total += name.len() + value.len();
    }
    if total > MAX_HEADER_TOTAL_BYTES {
        return Err(error(format!(
            "headers exceed the {MAX_HEADER_TOTAL_BYTES} byte total cap"
        )));
    }
    Ok(())
}

fn is_header_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn error(message: impl Into<String>) -> HeaderError {
    HeaderError {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // parses trimmed headers and ignores blank lines
    #[test]
    fn parse_trimmed_hdrs_ignores_blank_lines() {
        let headers = parse_session_headers(
            "Authorization: Bearer secret\n\nX-Trace:  abc  \nAccept: application/json\n",
        )
        .unwrap();
        assert_eq!(
            headers,
            vec![
                ("Authorization".to_string(), "Bearer secret".to_string()),
                ("X-Trace".to_string(), "abc".to_string()),
                ("Accept".to_string(), "application/json".to_string()),
            ]
        );
        assert!(parse_session_headers(" \n\t\n").unwrap().is_empty());
    }

    // rejects malformed ambiguous and duplicate headers
    #[test]
    fn rej_malformed_ambiguous_and_dup_hdrs() {
        for input in [
            "Missing colon",
            "Bad Name: value",
            ": value",
            "X-Test: one\nx-test: two",
            "X-Test: one\r\nX-Other: two",
            "X-Test: bad\u{7f}",
        ] {
            assert!(parse_session_headers(input).is_err(), "accepted {input:?}");
        }
    }

    #[test]
    fn validates_programmatic_header_pairs() {
        assert!(
            validate_session_headers(&[("Bad Name".to_string(), "value".to_string())]).is_err()
        );
        assert!(validate_session_headers(&[
            ("X-Test".to_string(), "one".to_string()),
            ("x-test".to_string(), "two".to_string()),
        ])
        .is_err());
    }

    #[test]
    fn enforces_count_name_value_and_total_caps() {
        let too_many = (0..=MAX_SESSION_HEADERS)
            .map(|index| format!("X-{index}: value"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(parse_session_headers(&too_many).is_err());
        assert!(parse_session_headers(&format!("{}: value", "X".repeat(129))).is_err());
        assert!(parse_session_headers(&format!("X-Test: {}", "v".repeat(4097))).is_err());
        let input = "X-Test: value\n".repeat(1800);
        assert!(parse_session_headers(&input).is_err());
    }
}
