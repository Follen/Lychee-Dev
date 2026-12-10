use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaCallExpr, LuaExpr, LuaFuncStat, LuaIndexKey, LuaLanguageLevel,
    LuaLexer, LuaLiteralToken, LuaParser, LuaSyntaxTree, LuaTokenKind, ParserConfig, Reader,
};

pub(crate) const COMPLEXITY_LIMIT: &str = "Lua input exceeds the syntax complexity limit";

pub(crate) fn parse(text: &str) -> Result<LuaSyntaxTree, usize> {
    let config = ParserConfig::with_level(LuaLanguageLevel::Lua51);
    if text.len() > u32::MAX as usize {
        return Err(0);
    }
    // The parser and Emmy's type inference use recursive AST walks. Bound deeply
    // nested user input before either receives it. The lexer ignores strings.
    if text.len() >= 256 {
        use LuaTokenKind as K;
        let mut delimiters = 0usize;
        let mut blocks = 0usize;
        let mut operators = 0usize;
        let mut previous = K::None;
        for token in LuaLexer::new(Reader::new(text), config.lexer_config(), None).tokenize() {
            match token.kind {
                K::TkWhitespace | K::TkEndOfLine | K::TkShortComment | K::TkLongComment => continue,
                K::TkLeftBracket | K::TkLeftParen | K::TkLeftBrace => {
                    delimiters += 1;
                    if matches!(previous, K::TkRightParen | K::TkRightBracket) {
                        operators += 1;
                    }
                }
                K::TkRightBracket | K::TkRightParen | K::TkRightBrace => {
                    delimiters = delimiters.saturating_sub(1);
                }
                K::TkFunction | K::TkIf | K::TkDo | K::TkRepeat => {
                    blocks += 1;
                    operators = 0;
                }
                K::TkEnd | K::TkUntil => {
                    blocks = blocks.saturating_sub(1);
                    operators = 0;
                }
                K::TkComma
                | K::TkAssign
                | K::TkSemicolon
                | K::TkLocal
                | K::TkThen
                | K::TkElse
                | K::TkElseIf
                | K::TkReturn => operators = 0,
                K::TkName
                    if matches!(
                        previous,
                        K::TkName
                            | K::TkRightParen
                            | K::TkRightBrace
                            | K::TkRightBracket
                            | K::TkString
                            | K::TkInt
                            | K::TkFloat
                    ) =>
                {
                    operators = 0
                }
                K::TkDot
                | K::TkColon
                | K::TkAnd
                | K::TkOr
                | K::TkNot
                | K::TkLen
                | K::TkPlus
                | K::TkMinus
                | K::TkMul
                | K::TkDiv
                | K::TkPow
                | K::TkConcat
                | K::TkMod
                | K::TkEq
                | K::TkNe
                | K::TkLt
                | K::TkLe
                | K::TkGt
                | K::TkGe => operators += 1,
                _ => {}
            }
            if delimiters + blocks + operators >= 128 {
                return Err(token.range.start_offset);
            }
            previous = token.kind;
        }
    }
    Ok(LuaParser::parse(text, config))
}

pub(crate) fn args(call: &LuaCallExpr) -> Vec<LuaExpr> {
    call.get_args_list()
        .map(|list| list.get_args().collect())
        .unwrap_or_default()
}

pub(crate) fn literal_string(expr: &LuaExpr) -> Option<String> {
    if let LuaExpr::LiteralExpr(literal) = expr
        && let Some(LuaLiteralToken::String(token)) = literal.get_literal()
    {
        return Some(token.get_value());
    }
    None
}

pub(crate) fn key_name(key: LuaIndexKey) -> Option<String> {
    match key {
        LuaIndexKey::Name(token) => Some(token.get_text().into()),
        LuaIndexKey::String(token) => Some(token.get_value()),
        LuaIndexKey::Integer(token) => match token.get_number_value() {
            emmylua_parser::NumberResult::Int(n) => Some(n.to_string()),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn path(expr: &LuaExpr) -> Option<String> {
    let mut current = expr.clone();
    let mut fields: Vec<String> = Vec::new();
    loop {
        match current {
            LuaExpr::NameExpr(name) => {
                let mut root = name.get_name_text()?;
                for field in fields.into_iter().rev() {
                    root.push('.');
                    root.push_str(&field);
                }
                return Some(root);
            }
            LuaExpr::IndexExpr(index) => {
                let field: String = key_name(index.get_index_key()?)?;
                if field.contains('.') {
                    return None;
                }
                fields.push(field);
                current = index.get_prefix_expr()?;
            }
            LuaExpr::ParenExpr(paren) => current = paren.get_expr()?,
            _ => return None,
        }
    }
}

pub(crate) fn start(node: &impl LuaAstNode) -> usize {
    u32::from(node.get_range().start()) as usize
}

pub(crate) fn end(node: &impl LuaAstNode) -> usize {
    u32::from(node.get_range().end()) as usize
}

pub(crate) fn method_target(expr: &LuaExpr) -> bool {
    matches!(expr, LuaExpr::IndexExpr(index) if index.get_index_token().is_some_and(|token| token.get_text() == ":"))
}

pub(crate) fn is_method(function: &LuaFuncStat) -> bool {
    function
        .get_func_name()
        .is_some_and(|name| method_target(&name.to_expr()))
}
