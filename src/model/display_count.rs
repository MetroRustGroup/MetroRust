pub fn parse_display_count(text: Option<&str>) -> Option<i32> {
    let value = text?.trim();
    let start = value.find(|c: char| c.is_ascii_digit())?;
    let rest = &value[start..];
    let num_end = rest
        .find(|c: char| {
            !c.is_ascii_digit()
                && !matches!(c, ',' | '.' | '\'' | ' ' | '\u{00a0}' | '\u{202f}' | '\u{066c}' | '\u{2019}')
        })
        .unwrap_or(rest.len());
    let numeric = rest[..num_end].trim();
    let suffix = &rest[num_end..];
    if !suffix.is_empty() && !suffix.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let unit: String = suffix
        .trim_start()
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect();
    if matches!(unit.as_str(), "K" | "k" | "M" | "m" | "B" | "b") || unit.ends_with('.') {
        return None;
    }
    let digits: String = numeric.chars().filter(char::is_ascii_digit).collect();
    digits.parse::<i32>().ok()
}
