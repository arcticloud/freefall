//! Text rules for spoken replies, kept free of Windows calls for testing.

/// Settings rate (1.0 = normal) to `SpeechSynthesizerOptions.SpeakingRate`,
/// which takes 0.5..6.0; above 3x speech is not followable.
pub fn speaking_rate(rate: f64) -> f64 {
    if rate.is_finite() { rate.clamp(0.5, 3.0) } else { 1.0 }
}

/// More Cyrillic than Latin letters: an English-only default voice would
/// skip or spell such a line, so a Russian voice is picked when installed.
pub fn is_cyrillic_text(text: &str) -> bool {
    let (mut cyr, mut lat) = (0, 0);
    for c in text.chars() {
        if ('\u{0400}'..='\u{04FF}').contains(&c) {
            cyr += 1;
        } else if c.is_ascii_alphabetic() {
            lat += 1;
        }
    }
    cyr > lat
}

/// Pieces to synthesise one after another so a long reply starts speaking
/// after its first sentence is rendered, not after the whole text. The first
/// piece is the first sentence; later ones are merged up to about `target`
/// characters (fewer synthesiser calls, natural prosody within a piece).
pub fn speech_pieces(text: &str, target: usize) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        let end = matches!(c, '.' | '!' | '?' | '\u{2026}' | '\n');
        if end && chars.peek().is_none_or(|n| n.is_whitespace()) {
            let s = cur.trim();
            if !s.is_empty() {
                sentences.push(s.to_owned());
            }
            cur.clear();
        }
    }
    let rest = cur.trim();
    if !rest.is_empty() {
        sentences.push(rest.to_owned());
    }
    let mut pieces: Vec<String> = Vec::new();
    for (i, s) in sentences.into_iter().enumerate() {
        match pieces.last_mut() {
            Some(last) if i > 1 && last.chars().count() + s.chars().count() < target => {
                last.push(' ');
                last.push_str(&s);
            }
            _ => pieces.push(s),
        }
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_is_clamped() {
        assert_eq!(speaking_rate(1.0), 1.0);
        assert_eq!(speaking_rate(0.1), 0.5);
        assert_eq!(speaking_rate(10.0), 3.0);
        assert_eq!(speaking_rate(f64::NAN), 1.0);
    }

    #[test]
    fn cyrillic_detection() {
        assert!(is_cyrillic_text("Готово, файл сохранён в Documents"));
        assert!(!is_cyrillic_text("Saved the report to Документы"));
    }

    #[test]
    fn first_sentence_alone_then_merged() {
        let p = speech_pieces("Done. I saved the file. It is in Documents. Open it?", 200);
        assert_eq!(p, vec!["Done.", "I saved the file. It is in Documents. Open it?"]);
    }

    #[test]
    fn keeps_decimals_and_urls_whole() {
        let p = speech_pieces("Version 2.5 is out.Really", 200);
        assert_eq!(p, vec!["Version 2.5 is out.Really"]);
        assert_eq!(speech_pieces("  ", 200), Vec::<String>::new());
        assert_eq!(speech_pieces("No full stop", 200), vec!["No full stop"]);
    }

    #[test]
    fn long_text_is_split_near_target() {
        let s = "This sentence has about forty characters. ".repeat(20);
        let p = speech_pieces(&s, 200);
        assert!(p.len() > 3);
        assert!(p.iter().all(|x| x.chars().count() < 200 + 50));
        assert_eq!(p.join(" "), s.trim());
    }
}
