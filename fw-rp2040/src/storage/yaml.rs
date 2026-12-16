//! Minimal YAML subset for `cfg.yml`
//!
//! One `key: value` per line, in up to two levels: a key without a value starts
//! a section, and the indented keys below it belong to it.
//!
//! ```yaml
//! section:        # a comment
//!   key1: value1
//!   key2: "value # not a comment"
//! key3: value3
//! ```
//!
//! `#` starts a comment at the start of a line or after a space. Values are
//! plain or quoted (`"..."`, `'...'`, without escapes) scalars. Lines that don't
//! fit (lists, multi-line values, deeper levels) are skipped.

/// A `key: value` line, with the section it is in (`None` at the top level)
#[derive(Debug, PartialEq)]
pub struct Entry<'a> {
    pub section: Option<&'a str>,
    pub key: &'a str,
    pub value: &'a str,
}

/// The entries of `text`, in order
pub fn entries(text: &str) -> Entries<'_> {
    Entries {
        lines: text.lines(),
        section: None,
        key_indent: None,
    }
}

pub struct Entries<'a> {
    lines: core::str::Lines<'a>,
    /// Current section
    section: Option<&'a str>,
    /// Indentation of the current section's keys (from its first key)
    key_indent: Option<usize>,
}

impl<'a> Iterator for Entries<'a> {
    type Item = Entry<'a>;

    fn next(&mut self) -> Option<Entry<'a>> {
        for line in self.lines.by_ref() {
            let content = line.trim_start();
            if content.is_empty() || content.starts_with('#') {
                continue;
            }
            let indent = line.len() - content.len();
            let Some((key, value)) = split_key_value(content) else {
                continue;
            };

            if indent == 0 {
                // Top level: a section (no value) or an entry
                self.key_indent = None;
                if value.is_empty() {
                    self.section = Some(key);
                    continue;
                }
                self.section = None;
                return Some(Entry {
                    section: None,
                    key,
                    value,
                });
            }

            // Indented: a key of the current section, if at its key indentation
            let Some(section) = self.section else {
                continue;
            };
            if *self.key_indent.get_or_insert(indent) != indent || value.is_empty() {
                continue; // deeper level
            }
            return Some(Entry {
                section: Some(section),
                key,
                value,
            });
        }
        None
    }
}

/// Splits `key: value  # comment` into key and value (empty for a section)
fn split_key_value(content: &str) -> Option<(&str, &str)> {
    // The colon must end the line or be followed by a space (not `a:b`)
    let colon = content
        .match_indices(':')
        .map(|(i, _)| i)
        .find(|&i| matches!(content.as_bytes().get(i + 1), None | Some(b' ' | b'\t')))?;
    let key = content[..colon].trim_end();
    if key.is_empty() || key.starts_with(['-', '"', '\'']) {
        return None; // list item or quoted key: not supported
    }
    let rest = content[colon + 1..].trim_start();
    let value = match rest.chars().next() {
        Some(quote @ ('"' | '\'')) => {
            let inner = &rest[1..];
            &inner[..inner.find(quote)?]
        }
        _ => strip_comment(rest).trim_end(),
    };
    Some((key, value))
}

/// Cuts `text` at a `#` that starts it or follows a space
fn strip_comment(text: &str) -> &str {
    let bytes = text.as_bytes();
    match (0..bytes.len())
        .find(|&i| bytes[i] == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t')))
    {
        Some(i) => &text[..i],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<(Option<&str>, &str, &str)> {
        entries(text).map(|e| (e.section, e.key, e.value)).collect()
    }

    #[test]
    fn two_levels() {
        let text = "\
# header comment
parent: # a comment in yaml
  option1: value1
  option2: value2   # trailing comment
option3: value3
";
        assert_eq!(
            all(text),
            [
                (Some("parent"), "option1", "value1"),
                (Some("parent"), "option2", "value2"),
                (None, "option3", "value3"),
            ]
        );
    }

    #[test]
    fn comments_and_quotes() {
        let text = "\
a: x#y
b: \"q # not a comment\"  # comment
c: 'single'
d: \"unterminated
e:
    # indented comment

    f: 4
";
        assert_eq!(
            all(text),
            [
                (None, "a", "x#y"),
                (None, "b", "q # not a comment"),
                (None, "c", "single"),
                (Some("e"), "f", "4"),
            ]
        );
    }

    #[test]
    fn unsupported_lines_are_skipped() {
        let text = "  orphan: 1
url: http://x
list:
  - item
sec:
  key: 1
  deeper:
    third: 3
  key2: 2
no colon here
a:b
\tt: 5
";
        assert_eq!(
            all(text),
            [
                (None, "url", "http://x"),
                (Some("sec"), "key", "1"),
                (Some("sec"), "key2", "2"),
            ]
        );
    }

    #[test]
    fn windows_line_endings() {
        assert_eq!(all("s:\r\n  k: v\r\n"), [(Some("s"), "k", "v")]);
    }
}
