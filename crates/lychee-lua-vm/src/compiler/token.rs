//! Token types produced by the lexer.
//!
//! Token variants follow PUC-Rio's ordering: 21 reserved words (alphabetical),
//! 6 multi-character operators, 3 literal types, single-character tokens via
//! `Char(u8)`, and `Eos` for end-of-stream.

use std::fmt;

/// Source position for error reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Line number (1-based).
    pub line: u32,
    /// Column number (1-based).
    pub column: u32,
}

impl Span {
    /// Creates a new span at the given line and column.
    #[must_use]
    pub fn new(line: u32, column: u32) -> Self {
        Self { line, column }
    }
}

macro_rules! tokens {
    ($($variant:ident => $spelling:literal),+ $(,)?) => {
        /// Lua token. String literals retain raw bytes after escape processing.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Token {
            $($variant,)+ Number(f64), Name(String), Str(Vec<u8>), Char(u8), Eos,
        }

        /// Token classification without cloning literal contents.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum TokenKind {
            $($variant,)+ Number, Name, Str, Char(u8), Eos,
        }

        impl Token {
            #[must_use]
            pub fn kind(&self) -> TokenKind {
                match self {
                    $(Self::$variant => TokenKind::$variant,)+
                    Self::Number(_) => TokenKind::Number,
                    Self::Name(_) => TokenKind::Name,
                    Self::Str(_) => TokenKind::Str,
                    Self::Char(ch) => TokenKind::Char(*ch),
                    Self::Eos => TokenKind::Eos,
                }
            }

            fn label(&self) -> &'static str {
                match self {
                    $(Self::$variant => $spelling,)+
                    Self::Number(_) => "<number>",
                    Self::Name(_) => "<name>",
                    Self::Str(_) => "<string>",
                    Self::Eos => "<eof>",
                    Self::Char(_) => unreachable!("characters are formatted directly"),
                }
            }
        }
    };
}

tokens! {
    And => "and",
    Break => "break",
    Do => "do",
    Else => "else",
    ElseIf => "elseif",
    End => "end",
    False => "false",
    For => "for",
    Function => "function",
    If => "if",
    In => "in",
    Local => "local",
    Nil => "nil",
    Not => "not",
    Or => "or",
    Repeat => "repeat",
    Return => "return",
    Then => "then",
    True => "true",
    Until => "until",
    While => "while",
    Concat => "..",
    Dots => "...",
    Eq => "==",
    Ge => ">=",
    Le => "<=",
    Ne => "~=",
}

/// All 21 reserved words in PUC-Rio order (alphabetical).
/// Used by tests to validate `lookup_keyword` correctness.
#[cfg(test)]
const RESERVED_WORDS: &[(&str, Token)] = &[
    ("and", Token::And),
    ("break", Token::Break),
    ("do", Token::Do),
    ("else", Token::Else),
    ("elseif", Token::ElseIf),
    ("end", Token::End),
    ("false", Token::False),
    ("for", Token::For),
    ("function", Token::Function),
    ("if", Token::If),
    ("in", Token::In),
    ("local", Token::Local),
    ("nil", Token::Nil),
    ("not", Token::Not),
    ("or", Token::Or),
    ("repeat", Token::Repeat),
    ("return", Token::Return),
    ("then", Token::Then),
    ("true", Token::True),
    ("until", Token::Until),
    ("while", Token::While),
];

/// O(1) keyword lookup dispatching on (length, first byte).
///
/// Compiles to a jump table. At most one `memcmp` per call.
/// Returns `None` for non-keyword identifiers.
#[inline]
pub(crate) fn lookup_keyword(bytes: &[u8]) -> Option<Token> {
    let &first = bytes.first()?;
    match (bytes.len(), first) {
        (2, b'd') if bytes == b"do" => Some(Token::Do),
        (2, b'i') => {
            if bytes[1] == b'f' {
                Some(Token::If)
            } else if bytes[1] == b'n' {
                Some(Token::In)
            } else {
                None
            }
        }
        (2, b'o') if bytes[1] == b'r' => Some(Token::Or),
        (3, b'a') if bytes == b"and" => Some(Token::And),
        (3, b'e') if bytes == b"end" => Some(Token::End),
        (3, b'f') if bytes == b"for" => Some(Token::For),
        (3, b'n') => {
            if bytes == b"nil" {
                Some(Token::Nil)
            } else if bytes == b"not" {
                Some(Token::Not)
            } else {
                None
            }
        }
        (4, b'e') if bytes == b"else" => Some(Token::Else),
        (4, b't') => {
            if bytes == b"then" {
                Some(Token::Then)
            } else if bytes == b"true" {
                Some(Token::True)
            } else {
                None
            }
        }
        (5, b'b') if bytes == b"break" => Some(Token::Break),
        (5, b'f') if bytes == b"false" => Some(Token::False),
        (5, b'l') if bytes == b"local" => Some(Token::Local),
        (5, b'u') if bytes == b"until" => Some(Token::Until),
        (5, b'w') if bytes == b"while" => Some(Token::While),
        (6, b'e') if bytes == b"elseif" => Some(Token::ElseIf),
        (6, b'r') => {
            if bytes == b"repeat" {
                Some(Token::Repeat)
            } else if bytes == b"return" {
                Some(Token::Return)
            } else {
                None
            }
        }
        (8, b'f') if bytes == b"function" => Some(Token::Function),
        _ => None,
    }
}

impl Token {
    /// Unquoted PUC-Rio token name for diagnostics.
    #[must_use]
    pub fn token2str(&self) -> String {
        match self {
            Self::Char(c) if c.is_ascii_control() => format!("char({c})"),
            Self::Char(c) => char::from(*c).to_string(),
            _ => self.label().to_owned(),
        }
    }

    /// Returns the token name quoted with single quotes for error messages.
    ///
    /// Wraps `token2str()` result with `'...'` (PUC-Rio's `LUA_QS` pattern).
    /// Used in `error_expected` and similar contexts.
    #[must_use]
    pub fn display_name(&self) -> String {
        format!("'{}'", self.token2str())
    }

    /// Returns the token text for "near" error messages, quoted with `'...'`.
    ///
    /// Matches PUC-Rio's `txtToken` + `LUA_QS`: for Name, Number, and String
    /// tokens, returns the actual content quoted. For other tokens, returns
    /// `token2str()` quoted with `'...'`.
    #[must_use]
    pub fn txt_token(&self) -> String {
        match self {
            Self::Name(s) => format!("'{s}'"),
            Self::Number(n) => format!("'{n}'"),
            Self::Str(s) => {
                let text = String::from_utf8_lossy(s);
                format!("'{text}'")
            }
            _ => format!("'{}'", self.token2str()),
        }
    }

    /// Returns `true` if this token is a block-closing keyword.
    ///
    /// Block followers terminate statement lists. Used by the parser
    /// to detect the end of a block.
    #[must_use]
    pub fn is_block_follow(&self) -> bool {
        matches!(
            self,
            Self::Else | Self::ElseIf | Self::End | Self::Until | Self::Eos
        )
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::Name(s) => write!(f, "{s}"),
            Self::Str(s) => {
                let lossy = String::from_utf8_lossy(s);
                write!(f, "{lossy}")
            }
            Self::Char(c) => write!(f, "{}", char::from(*c)),
            _ => f.write_str(self.label()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_construction() {
        let span = Span::new(1, 5);
        assert_eq!(span.line, 1);
        assert_eq!(span.column, 5);
    }

    #[test]
    fn reserved_word_display_names() {
        assert_eq!(Token::And.display_name(), "'and'");
        assert_eq!(Token::Function.display_name(), "'function'");
        assert_eq!(Token::While.display_name(), "'while'");
    }

    #[test]
    fn operator_display_names() {
        assert_eq!(Token::Concat.display_name(), "'..'");
        assert_eq!(Token::Dots.display_name(), "'...'");
        assert_eq!(Token::Eq.display_name(), "'=='");
        assert_eq!(Token::Ge.display_name(), "'>='");
        assert_eq!(Token::Le.display_name(), "'<='");
        assert_eq!(Token::Ne.display_name(), "'~='");
    }

    #[test]
    fn literal_display_names() {
        // display_name wraps with '...' (LUA_QS)
        assert_eq!(Token::Number(3.0).display_name(), "'<number>'");
        assert_eq!(Token::Name("foo".into()).display_name(), "'<name>'");
        assert_eq!(Token::Str(b"hello".to_vec()).display_name(), "'<string>'");
    }

    #[test]
    fn char_display_names() {
        assert_eq!(Token::Char(b'+').display_name(), "'+'");
        assert_eq!(Token::Char(b'(').display_name(), "'('");
        assert_eq!(Token::Char(b'=').display_name(), "'='");
    }

    #[test]
    fn eos_display_name() {
        // display_name wraps <eof> with '...' (LUA_QS)
        assert_eq!(Token::Eos.display_name(), "'<eof>'");
    }

    #[test]
    fn token2str_unquoted() {
        assert_eq!(Token::And.token2str(), "and");
        assert_eq!(Token::Eos.token2str(), "<eof>");
        assert_eq!(Token::Char(b'+').token2str(), "+");
        assert_eq!(Token::Concat.token2str(), "..");
    }

    #[test]
    fn token_display() {
        assert_eq!(format!("{}", Token::And), "and");
        assert_eq!(format!("{}", Token::Concat), "..");
        assert_eq!(format!("{}", Token::Number(42.0)), "42");
        assert_eq!(format!("{}", Token::Name("x".into())), "x");
        assert_eq!(format!("{}", Token::Char(b'+')), "+");
        assert_eq!(format!("{}", Token::Eos), "<eof>");
    }

    #[test]
    fn token_kind_erases_payload_but_preserves_syntax_kind() {
        assert_eq!(Token::Name("x".into()).kind(), TokenKind::Name);
        assert_eq!(Token::Number(1.5).kind(), TokenKind::Number);
        assert_eq!(Token::Str(b"hi".to_vec()).kind(), TokenKind::Str);
        assert_eq!(Token::Char(b'(').kind(), TokenKind::Char(b'('));
        assert_eq!(Token::ElseIf.kind(), TokenKind::ElseIf);
    }

    #[test]
    fn block_follow_tokens() {
        assert!(Token::Else.is_block_follow());
        assert!(Token::ElseIf.is_block_follow());
        assert!(Token::End.is_block_follow());
        assert!(Token::Until.is_block_follow());
        assert!(Token::Eos.is_block_follow());
        assert!(!Token::And.is_block_follow());
        assert!(!Token::Name("x".into()).is_block_follow());
        assert!(!Token::Char(b'+').is_block_follow());
    }

    #[test]
    fn reserved_words_count() {
        assert_eq!(RESERVED_WORDS.len(), 21);
    }

    #[test]
    fn lookup_keyword_matches_reserved_words() {
        for &(word, ref expected) in RESERVED_WORDS {
            let result = lookup_keyword(word.as_bytes());
            assert_eq!(
                result.as_ref(),
                Some(expected),
                "lookup_keyword({word:?}) failed"
            );
        }
        // Non-keywords return None.
        assert_eq!(lookup_keyword(b"foo"), None);
        assert_eq!(lookup_keyword(b"And"), None);
        assert_eq!(lookup_keyword(b"IF"), None);
        assert_eq!(lookup_keyword(b""), None);
    }

    #[test]
    fn reserved_words_sorted() {
        for window in RESERVED_WORDS.windows(2) {
            assert!(
                window[0].0 < window[1].0,
                "not sorted: {} >= {}",
                window[0].0,
                window[1].0
            );
        }
    }

    #[test]
    fn token_equality() {
        assert_eq!(Token::And, Token::And);
        assert_eq!(Token::Number(1.0), Token::Number(1.0));
        assert_ne!(Token::Number(1.0), Token::Number(2.0));
        assert_eq!(Token::Name("x".into()), Token::Name("x".into()));
        assert_ne!(Token::Name("x".into()), Token::Name("y".into()));
    }
}
