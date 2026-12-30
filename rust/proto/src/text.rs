//! Text that came from somewhere else and goes on a screen or into a log line.

/// Control, format (bidi, zero-width, tags), separator and private-use characters cannot be shown safely.
pub fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E000}'..='\u{F8FF}' | '\u{E0000}'..='\u{E007F}' | '\u{F0000}'..='\u{10FFFF}')
}

/// Without what cannot be shown, and at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !invisible(*c)).take(max).collect()
}
