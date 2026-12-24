//! Shared pipe-delimited (`|`) log formatting, lossless escaping, and schema version header helpers.
//!
//! All Pandora logs across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`
//! standardize on the pipe bar (`|`) as their field delimiter with an explicit integer schema
//! version comment header (`# pandora_schema_version=<N>`) and lossless escaping so every record
//! stays on a single physical line across 100 MiB line-boundary rotation boundaries.
//!
//! ## Escaping Rules (Lossless, Single-Line)
//!
//! When encoding a field:
//! - `\`  -> `\\`
//! - `|`  -> `\|`
//! - `\r` -> `\r`
//! - `\n` -> `\n`
//!
//! All other UTF-8 characters (including quotes `"`, commas `,`, semicolons `;`, tabs, and
//! spreadsheet formula characters like `=`, `+`, `-`, `@`) are stored verbatim without quoting.
//! Decoding reverses the exact four escape sequences losslessly.

/// Prefix of the schema version comment line at the top of every pipe-delimited Pandora log.
pub const PANDORA_SCHEMA_VERSION_PREFIX: &str = "# pandora_schema_version=";

/// Field delimiter used across all Pandora pipe-delimited logs.
pub const PIPE_DELIMITER: char = '|';

/// Formats the canonical schema version header line: `# pandora_schema_version=<version>`.
pub fn format_schema_version_header(version: u32) -> String {
    format!("{PANDORA_SCHEMA_VERSION_PREFIX}{version}")
}

/// Parses the `# pandora_schema_version=<N>` header from the leading comment lines of `text`,
/// returning `None` if no version comment appears before the first non-comment line.
pub fn parse_schema_version_header(text: &str) -> Option<u32> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(PANDORA_SCHEMA_VERSION_PREFIX) {
            if let Ok(v) = rest.trim().parse::<u32>() {
                return Some(v);
            }
        }
        if !trimmed.starts_with('#') {
            break;
        }
    }
    None
}

/// Escapes a single field for inclusion in a pipe-delimited (`|`) log line.
///
/// Guarantees the returned string contains no unescaped `|`, `\r`, or `\n` characters and
/// round-trips losslessly through [`unescape_pipe_field`] and [`split_pipe_fields`].
pub fn escape_pipe_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '|' => out.push_str(r"\|"),
            '\r' => out.push_str(r"\r"),
            '\n' => out.push_str(r"\n"),
            other => out.push(other),
        }
    }
    out
}

/// Unescapes a single pipe-escaped field produced by [`escape_pipe_field`].
pub fn unescape_pipe_field(escaped: &str) -> String {
    let mut out = String::with_capacity(escaped.len());
    let mut chars = escaped.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('|') => out.push('|'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Joins an iterator of raw field strings into a single pipe-delimited (`|`) line, applying
/// [`escape_pipe_field`] to every field.
pub fn join_pipe_fields<S: AsRef<str>>(fields: &[S]) -> String {
    let mut out = String::new();
    for (idx, field) in fields.iter().enumerate() {
        if idx > 0 {
            out.push(PIPE_DELIMITER);
        }
        out.push_str(&escape_pipe_field(field.as_ref()));
    }
    out
}

/// Splits a pipe-delimited (`|`) line into unescaped field strings.
///
/// Escaped pipes (`\|`), backslashes (`\\`), and `\r`/`\n` sequences inside fields are decoded
/// losslessly without splitting on `\|`.
pub fn split_pipe_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some('\\') => current.push('\\'),
                Some('|') => current.push('|'),
                Some('r') => current.push('\r'),
                Some('n') => current.push('\n'),
                Some(other) => {
                    current.push('\\');
                    current.push(other);
                }
                None => current.push('\\'),
            },
            '|' => {
                fields.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_escape_round_trips_special_chars_quotes_and_formulas() {
        let samples = vec![
            "",
            "plain text",
            "3458A Slot 1 [192.0.2.10|gpib0|22]",
            r"C:\bench\logs\file.log",
            "line1\nline2\r\nline3",
            r#"quoted "value", with, commas; and ; semicolons"#,
            "=CMD|' /C calc'!A0",
            "+1.000000E+01|-2.5E-03|=SUM(A1:A2)",
            r"trailing backslash \",
            r"escaped pipe \| and double \\",
        ];
        let joined = join_pipe_fields(&samples);
        assert!(!joined.contains('\n'));
        assert!(!joined.contains('\r'));
        let split = split_pipe_fields(&joined);
        assert_eq!(split, samples);
    }

    #[test]
    fn schema_version_header_parses_before_data() {
        let text = "# pandora_schema_version=4\n# extra comment\na|b|c\n1|2|3\n";
        assert_eq!(parse_schema_version_header(text), Some(4));
        let no_hdr = "a|b|c\n# pandora_schema_version=9\n";
        assert_eq!(parse_schema_version_header(no_hdr), None);
    }
}
