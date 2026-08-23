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

pub fn optional_f64_6(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.6}")).unwrap_or_default()
}

pub fn optional_f64_8(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.8}")).unwrap_or_default()
}

pub fn optional_f64_12(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.12}"))
        .unwrap_or_default()
}

pub fn optional_finite_f64_6(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.6}"))
        .unwrap_or_default()
}

pub fn optional_finite_f64_8(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.8}"))
        .unwrap_or_default()
}

pub fn optional_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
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

    #[test]
    fn optional_scalars_preserve_precision_and_finite_policy() {
        assert_eq!(super::optional_f64_6(Some(1.23456789)), "1.234568");
        assert_eq!(super::optional_f64_12(Some(1.25)), "1.250000000000");
        assert_eq!(super::optional_finite_f64_8(Some(f64::NAN)), "");
        assert_eq!(super::optional_finite_f64_6(Some(f64::INFINITY)), "");
        assert_eq!(super::optional_i64(Some(42)), "42");
    }
}
