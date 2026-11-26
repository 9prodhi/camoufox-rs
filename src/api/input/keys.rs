//! Shared US-layout key descriptors for pressing and typing.

/// The physical US-layout key and legacy key code, plus typing's Shift state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyDescriptor {
    pub code: String,
    pub key: String,
    pub key_code: u32,
    pub shift: bool,
}

impl KeyDescriptor {
    /// Whether this character can be dispatched as a physical key.
    pub fn is_mappable(&self) -> bool {
        !self.code.is_empty()
    }
}

/// Map a named key or single printable character to Juggler's key fields.
///
/// Unknown printable characters retain their key and legacy codepoint but have
/// an empty physical `code`. Unknown names and control characters are errors.
///
/// # Why no `text`
///
/// Juggler's `Page.dispatchKeyEvent` routes a keydown through
/// `commitCompositionWith(text, …)` whenever `text` is present and differs from
/// `key`. The page then observes `event.key === "Process"`. In particular,
/// Enter with `text: "\r"` does not submit a form. Omit `text` to let Gecko
/// derive the character through the plain keydown path.
pub fn key_descriptor(name: &str) -> Result<KeyDescriptor, String> {
    let named = match name {
        "Enter" | "Return" => Some(("Enter", "Enter", 13)),
        "Tab" => Some(("Tab", "Tab", 9)),
        "Escape" | "Esc" => Some(("Escape", "Escape", 27)),
        "Backspace" => Some(("Backspace", "Backspace", 8)),
        "Delete" => Some(("Delete", "Delete", 46)),
        "ArrowUp" => Some(("ArrowUp", "ArrowUp", 38)),
        "ArrowDown" => Some(("ArrowDown", "ArrowDown", 40)),
        "ArrowLeft" => Some(("ArrowLeft", "ArrowLeft", 37)),
        "ArrowRight" => Some(("ArrowRight", "ArrowRight", 39)),
        "Home" => Some(("Home", "Home", 36)),
        "End" => Some(("End", "End", 35)),
        "PageUp" => Some(("PageUp", "PageUp", 33)),
        "PageDown" => Some(("PageDown", "PageDown", 34)),
        "Space" => Some(("Space", " ", 32)),
        _ => None,
    };
    if let Some((code, key, key_code)) = named {
        return Ok(KeyDescriptor {
            code: code.to_owned(),
            key: key.to_owned(),
            key_code,
            shift: false,
        });
    }

    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => {
            let upper = c.to_ascii_uppercase();
            let (code, key_code) = if c.is_ascii_alphabetic() {
                (format!("Key{upper}"), upper as u32)
            } else if c.is_ascii_digit() {
                (format!("Digit{c}"), c as u32)
            } else if let Some((code, key_code)) = punctuation_descriptor(c) {
                (code.to_owned(), key_code)
            } else {
                (String::new(), upper as u32)
            };
            Ok(KeyDescriptor {
                code,
                key: c.to_string(),
                key_code,
                shift: c.is_ascii_uppercase() || ":+<_>?~{|}\"!@#$%^&*()".contains(c),
            })
        }
        _ => Err(format!(
            "unknown key {name:?}; use a single character or one of: \
             Enter, Tab, Escape, Backspace, Delete, ArrowUp, ArrowDown, \
             ArrowLeft, ArrowRight, Home, End, PageUp, PageDown, Space"
        )),
    }
}

/// Describe a typing character, translating newlines and tabs to named keys.
/// Unmappable characters (including other controls) have an empty `code`.
pub fn char_descriptor(c: char) -> KeyDescriptor {
    let name = match c {
        '\n' => "Enter".to_owned(),
        '\t' => "Tab".to_owned(),
        _ => c.to_string(),
    };
    key_descriptor(&name).unwrap_or_else(|_| KeyDescriptor {
        code: String::new(),
        key: c.to_string(),
        key_code: c.to_ascii_uppercase() as u32,
        shift: false,
    })
}

// Physical US-layout codes: shifted forms share the unshifted key's keyCode,
// rather than using their character codepoint (e.g. '.' is Period/190, not 46).
fn punctuation_descriptor(c: char) -> Option<(&'static str, u32)> {
    Some(match c {
        '!' => ("Digit1", 49),
        '@' => ("Digit2", 50),
        '#' => ("Digit3", 51),
        '$' => ("Digit4", 52),
        '%' => ("Digit5", 53),
        '^' => ("Digit6", 54),
        '&' => ("Digit7", 55),
        '*' => ("Digit8", 56),
        '(' => ("Digit9", 57),
        ')' => ("Digit0", 48),
        ';' | ':' => ("Semicolon", 186),
        '=' | '+' => ("Equal", 187),
        ',' | '<' => ("Comma", 188),
        '-' | '_' => ("Minus", 189),
        '.' | '>' => ("Period", 190),
        '/' | '?' => ("Slash", 191),
        '`' | '~' => ("Backquote", 192),
        '[' | '{' => ("BracketLeft", 219),
        '\\' | '|' => ("Backslash", 220),
        ']' | '}' => ("BracketRight", 221),
        '\'' | '"' => ("Quote", 222),
        ' ' => ("Space", 32),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_descriptor(name: &str, code: &str, key: &str, key_code: u32, shift: bool) {
        let descriptor = key_descriptor(name).unwrap();
        assert_eq!(descriptor.code, code);
        assert_eq!(descriptor.key, key);
        assert_eq!(descriptor.key_code, key_code);
        assert_eq!(descriptor.shift, shift);
    }

    #[test]
    fn key_descriptor_maps_named_keys() {
        assert_descriptor("Enter", "Enter", "Enter", 13, false);
        assert_descriptor("ArrowDown", "ArrowDown", "ArrowDown", 40, false);
        assert_eq!(key_descriptor("Return").unwrap().key, "Enter");
        assert_eq!(key_descriptor("Esc").unwrap().key, "Escape");
    }

    #[test]
    fn key_descriptor_maps_single_characters() {
        assert_descriptor("a", "KeyA", "a", 65, false);
        assert_descriptor("7", "Digit7", "7", 55, false);
        assert_descriptor(".", "Period", ".", 190, false);
        assert_descriptor("/", "Slash", "/", 191, false);
        assert_descriptor(";", "Semicolon", ";", 186, false);
        assert_descriptor("?", "Slash", "?", 191, true);
    }

    #[test]
    fn key_descriptor_rejects_unknown_names() {
        let err = key_descriptor("Frobnicate").unwrap_err();
        assert!(err.contains("unknown key"), "got: {err}");
        assert!(err.contains("Enter"), "error lists valid keys: {err}");
        for name in ["", "\n", "\t"] {
            assert!(key_descriptor(name).is_err());
        }
    }

    #[test]
    fn shift_row_maps_to_digits() {
        for (name, code, key_code) in [
            ("!", "Digit1", 49),
            ("@", "Digit2", 50),
            ("#", "Digit3", 51),
            ("$", "Digit4", 52),
            ("%", "Digit5", 53),
            ("^", "Digit6", 54),
            ("&", "Digit7", 55),
            ("*", "Digit8", 56),
            ("(", "Digit9", 57),
            (")", "Digit0", 48),
        ] {
            assert_descriptor(name, code, name, key_code, true);
        }
    }

    #[test]
    fn uppercase_needs_shift() {
        assert_descriptor("A", "KeyA", "A", 65, true);
        assert_descriptor("a", "KeyA", "a", 65, false);
    }

    #[test]
    fn shifted_punctuation_needs_shift() {
        for (plain, shifted) in ";:=+,<-_.>/?`~[{\\|]}\'\""
            .chars()
            .collect::<Vec<_>>()
            .chunks_exact(2)
            .map(|pair| (pair[0], pair[1]))
        {
            let plain = char_descriptor(plain);
            let shifted = char_descriptor(shifted);
            assert!(plain.is_mappable());
            assert!(!plain.shift);
            assert!(shifted.shift);
            assert_eq!(plain.code, shifted.code);
            assert_eq!(plain.key_code, shifted.key_code);
        }
    }

    #[test]
    fn emoji_unmappable() {
        let descriptor = char_descriptor('🙂');
        assert!(!descriptor.is_mappable());
        assert_eq!(descriptor.key, "🙂");
        assert_eq!(descriptor.key_code, '🙂' as u32);
        assert!(!descriptor.shift);
    }

    #[test]
    fn newline_tab_chars() {
        assert_eq!(char_descriptor('\n'), key_descriptor("Enter").unwrap());
        assert_eq!(char_descriptor('\t'), key_descriptor("Tab").unwrap());
        assert_eq!(char_descriptor('\0').code, "");
        assert_eq!(char_descriptor('\0').key, "\0");
    }
}
