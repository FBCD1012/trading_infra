pub fn escape_field(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn quote_field(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

pub fn parse_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(character) = chars.next() {
        match character {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current);
                current = String::new();
            }
            _ => current.push(character),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    #[test]
    fn escape_field_quotes_commas_quotes_and_newlines() {
        assert_eq!(super::escape_field("plain"), "plain");
        assert_eq!(super::escape_field("a,b"), "\"a,b\"");
        assert_eq!(super::escape_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(super::escape_field("a\nb"), "\"a\nb\"");
    }

    #[test]
    fn parse_line_restores_escaped_fields() {
        assert_eq!(
            super::parse_line("alpha,\"a,b \"\"quote\"\"\",tail"),
            vec!["alpha", "a,b \"quote\"", "tail"]
        );
    }

    #[test]
    fn quote_field_always_quotes_for_fixed_wire_formats() {
        assert_eq!(super::quote_field("plain"), "\"plain\"");
        assert_eq!(super::quote_field("a\"b"), "\"a\"\"b\"");
    }
}
