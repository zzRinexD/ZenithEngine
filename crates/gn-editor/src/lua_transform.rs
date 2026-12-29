//! Reescritura quirúrgica de los literales de los globales
//! `position = {...}`, `size = {...}` y `rotation = <número>` en el
//! texto de un `.lua` (D132).
//!
//! Solo se tocan asignaciones de nivel superior (fuera de funciones,
//! bloques, tablas anidadas, comentarios y cadenas) cuyo lado derecho sea
//! un literal numérico o una tabla de literales numéricos. El resto del
//! archivo queda byte a byte igual.

use gn_script::UiTransform;

/// Nombres de los globales que se reescriben.
const TRANSFORM_NAMES: [&str; 3] = ["position", "size", "rotation"];

/// Resultado de reescribir un `.lua`: texto nuevo y mapa de ediciones para
/// conservar el cursor de una pestaña abierta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewrittenLua {
    pub text: String,
    replacements: Vec<Replacement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Replacement {
    start: usize,
    end: usize,
    text: String,
}

impl RewrittenLua {
    /// Traduce un índice de carácter (0-based) del texto original al texto
    /// reescrito: las ediciones anteriores al cursor desplazan su índice;
    /// un cursor dentro de un literal reemplazado queda al inicio del nuevo.
    pub fn map_char_index(&self, original: &str, char_index: usize) -> usize {
        let mut delta: isize = 0;
        for replacement in &self.replacements {
            let start_char = char_index_of_byte(original, replacement.start);
            let end_char = char_index_of_byte(original, replacement.end);
            let new_chars = replacement.text.chars().count();
            if char_index < start_char {
                break;
            }
            if char_index >= end_char {
                delta += new_chars as isize - (end_char - start_char) as isize;
            } else {
                return ((start_char as isize) + delta).max(0) as usize;
            }
        }
        ((char_index as isize) + delta).max(0) as usize
    }
}

fn char_index_of_byte(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .map_or_else(|| text.chars().count(), |prefix| prefix.chars().count())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Number,
    /// Cadena (corta o larga): se conserva como token opaco.
    Literal,
    Symbol(Symbol),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Symbol {
    Assign,
    EqEq,
    Comma,
    Semi,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Minus,
    Plus,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
    line: usize,
    end_line: usize,
}

/// Abre un corchete largo de Lua (`[[`, `[=[`, ...) en `at`. Devuelve el
/// inicio del contenido y el número de `=`.
fn long_bracket_open(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let mut level = 0usize;
    let mut index = at + 1;
    while bytes.get(index) == Some(&b'=') {
        level += 1;
        index += 1;
    }
    if bytes.get(index) == Some(&b'[') {
        Some((index + 1, level))
    } else {
        None
    }
}

/// Avanza hasta después del cierre `]=*]` correspondiente, contando líneas.
fn skip_long_bracket(
    bytes: &[u8],
    content_start: usize,
    level: usize,
    start_line: usize,
) -> (usize, usize) {
    let mut index = content_start;
    let mut line = start_line;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            line += 1;
            index += 1;
            continue;
        }
        if byte == b']' && is_long_bracket_close(bytes, index, level) {
            return (index + level + 2, line);
        }
        index += 1;
    }
    (bytes.len(), line)
}

fn is_long_bracket_close(bytes: &[u8], at: usize, level: usize) -> bool {
    let mut index = at + 1;
    for _ in 0..level {
        if bytes.get(index) != Some(&b'=') {
            return false;
        }
        index += 1;
    }
    bytes.get(index) == Some(&b']')
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    if bytes.get(start) == Some(&b'0') && matches!(bytes.get(start + 1), Some(&b'x') | Some(&b'X'))
    {
        let mut index = start + 2;
        while index < bytes.len()
            && (bytes[index].is_ascii_hexdigit()
                || bytes[index] == b'.'
                || matches!(bytes[index], b'p' | b'P' | b'+' | b'-'))
        {
            index += 1;
        }
        return index;
    }
    let mut index = start;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if bytes.get(index) == Some(&b'.') && bytes.get(index + 1) != Some(&b'.') {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
    }
    if matches!(bytes.get(index), Some(&b'e') | Some(&b'E')) {
        let mut probe = index + 1;
        if matches!(bytes.get(probe), Some(&b'+') | Some(&b'-')) {
            probe += 1;
        }
        if bytes.get(probe).is_some_and(|byte| byte.is_ascii_digit()) {
            index = probe;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
        }
    }
    index
}

fn lex(source: &str) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut line = 1usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'\n' => {
                line += 1;
                index += 1;
            }
            b' ' | b'\t' | b'\r' => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                let comment_start = index + 2;
                if let Some((content_start, level)) = long_bracket_open(bytes, comment_start) {
                    let (end, end_line) = skip_long_bracket(bytes, content_start, level, line);
                    index = end;
                    line = end_line;
                } else {
                    while index < bytes.len() && bytes[index] != b'\n' {
                        index += 1;
                    }
                }
            }
            b'"' | b'\'' => {
                let quote = byte;
                let start = index;
                let start_line = line;
                index += 1;
                while index < bytes.len() {
                    let current = bytes[index];
                    if current == b'\\' {
                        index += 1;
                        if index < bytes.len() {
                            if bytes[index] == b'\n' {
                                line += 1;
                            }
                            index += 1;
                        }
                    } else if current == quote {
                        index += 1;
                        break;
                    } else {
                        if current == b'\n' {
                            line += 1;
                        }
                        index += 1;
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Literal,
                    start,
                    end: index,
                    line: start_line,
                    end_line: line,
                });
            }
            b'[' => {
                if let Some((content_start, level)) = long_bracket_open(bytes, index) {
                    let start = index;
                    let start_line = line;
                    let (end, end_line) = skip_long_bracket(bytes, content_start, level, line);
                    index = end;
                    line = end_line;
                    tokens.push(Token {
                        kind: TokenKind::Literal,
                        start,
                        end: index,
                        line: start_line,
                        end_line: line,
                    });
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Symbol(Symbol::LBracket),
                        start: index,
                        end: index + 1,
                        line,
                        end_line: line,
                    });
                    index += 1;
                }
            }
            b'0'..=b'9' => {
                let end = scan_number(bytes, index);
                tokens.push(Token {
                    kind: TokenKind::Number,
                    start: index,
                    end,
                    line,
                    end_line: line,
                });
                index = end;
            }
            b'.' if bytes
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_digit()) =>
            {
                let end = scan_number(bytes, index);
                tokens.push(Token {
                    kind: TokenKind::Number,
                    start: index,
                    end,
                    line,
                    end_line: line,
                });
                index = end;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = index;
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                let word = source
                    .get(start..index)
                    .map(str::to_string)
                    .unwrap_or_default();
                tokens.push(Token {
                    kind: TokenKind::Ident(word),
                    start,
                    end: index,
                    line,
                    end_line: line,
                });
            }
            _ => {
                let (symbol, length) = match byte {
                    b'=' if bytes.get(index + 1) == Some(&b'=') => (Symbol::EqEq, 2),
                    b'=' => (Symbol::Assign, 1),
                    b',' => (Symbol::Comma, 1),
                    b';' => (Symbol::Semi, 1),
                    b'{' => (Symbol::LBrace, 1),
                    b'}' => (Symbol::RBrace, 1),
                    b'(' => (Symbol::LParen, 1),
                    b')' => (Symbol::RParen, 1),
                    b'[' => (Symbol::LBracket, 1),
                    b']' => (Symbol::RBracket, 1),
                    b'-' => (Symbol::Minus, 1),
                    b'+' => (Symbol::Plus, 1),
                    b'.' if bytes.get(index + 1) == Some(&b'.') => {
                        let length = if bytes.get(index + 2) == Some(&b'.') {
                            3
                        } else {
                            2
                        };
                        (Symbol::Other, length)
                    }
                    b'<' | b'>' | b'~' if bytes.get(index + 1) == Some(&b'=') => (Symbol::Other, 2),
                    b':' if bytes.get(index + 1) == Some(&b':') => (Symbol::Other, 2),
                    _ => (Symbol::Other, 1),
                };
                tokens.push(Token {
                    kind: TokenKind::Symbol(symbol),
                    start: index,
                    end: index + length,
                    line,
                    end_line: line,
                });
                index += length;
            }
        }
    }
    tokens
}

/// ¿La asignación de `index` empieza una sentencia de nivel superior?
fn is_statement_start(tokens: &[Token], index: usize) -> bool {
    let Some(token) = tokens.get(index) else {
        return false;
    };
    if index == 0 {
        return true;
    }
    let Some(previous) = tokens.get(index - 1) else {
        return true;
    };
    if token.line > previous.end_line {
        // `local` puede ir en una línea anterior al nombre (`local\nx = 1`):
        // sigue siendo una declaración local, no un global.
        return !matches!(&previous.kind, TokenKind::Ident(word) if word == "local");
    }
    match &previous.kind {
        TokenKind::Symbol(Symbol::Semi) => true,
        TokenKind::Ident(word) if matches!(word.as_str(), "end" | "until") => true,
        _ => false,
    }
}

/// Comprueba que tras el último token del literal (`last_index`) no siga
/// una continuación de expresión (operador, llamada, `and`/`or`).
fn ends_statement_after(tokens: &[Token], last_index: usize) -> bool {
    let Some(last) = tokens.get(last_index) else {
        return false;
    };
    let Some(next) = tokens.get(last_index + 1) else {
        return true;
    };
    if matches!(next.kind, TokenKind::Symbol(Symbol::Semi)) {
        return true;
    }
    if next.line <= last.end_line {
        return false;
    }
    match &next.kind {
        TokenKind::Symbol(_) => false,
        TokenKind::Ident(word) if matches!(word.as_str(), "and" | "or") => false,
        _ => true,
    }
}

#[derive(Debug, Clone, Copy)]
struct NumericLiteral {
    start: usize,
    end: usize,
    value: f32,
}

fn parse_lua_number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let (negative, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    let value = if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        if hex.contains('.') || hex.contains('p') || hex.contains('P') {
            return None;
        }
        u64::from_str_radix(hex, 16).ok()? as f64
    } else {
        rest.parse::<f64>().ok()?
    };
    if !value.is_finite() {
        return None;
    }
    Some(if negative { -value } else { value })
}

fn is_sign(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Symbol(Symbol::Minus) | TokenKind::Symbol(Symbol::Plus)
    )
}

fn numeric_literal_from_range(
    tokens: &[Token],
    start: usize,
    end: usize,
    source: &str,
) -> Option<NumericLiteral> {
    let slice = tokens.get(start..end)?;
    let (sign, number) = match slice {
        [number] if number.kind == TokenKind::Number => (None, number),
        [sign, number] if is_sign(sign) && number.kind == TokenKind::Number => (Some(sign), number),
        _ => return None,
    };
    let number_text = source.get(number.start..number.end)?;
    let signed = match sign {
        Some(sign) => {
            let sign_text = source.get(sign.start..sign.end)?;
            format!("{sign_text}{number_text}")
        }
        None => number_text.to_string(),
    };
    let value = parse_lua_number(&signed)? as f32;
    if !value.is_finite() {
        return None;
    }
    Some(NumericLiteral {
        start: sign.map_or(number.start, |sign| sign.start),
        end: number.end,
        value,
    })
}

fn parse_numeric_at(
    tokens: &[Token],
    index: usize,
    source: &str,
) -> Option<(NumericLiteral, usize)> {
    let token = tokens.get(index)?;
    if token.kind == TokenKind::Number {
        let literal = numeric_literal_from_range(tokens, index, index + 1, source)?;
        return Some((literal, index + 1));
    }
    if is_sign(token) {
        let number = tokens.get(index + 1)?;
        if number.kind != TokenKind::Number {
            return None;
        }
        let literal = numeric_literal_from_range(tokens, index, index + 2, source)?;
        return Some((literal, index + 2));
    }
    None
}

fn find_matching_brace(tokens: &[Token], open_index: usize) -> Option<usize> {
    if !matches!(
        tokens.get(open_index).map(|token| &token.kind),
        Some(TokenKind::Symbol(Symbol::LBrace))
    ) {
        return None;
    }
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open_index) {
        match token.kind {
            TokenKind::Symbol(Symbol::LBrace) => depth += 1,
            TokenKind::Symbol(Symbol::RBrace) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone)]
enum FieldKey {
    Keyed(String),
    BracketKeyed,
    Positional(usize),
}

#[derive(Debug, Clone)]
struct Field {
    key: FieldKey,
    value_start: usize,
    value_end: usize,
}

fn classify_field(tokens: &[Token], start: usize, end: usize, positional: usize) -> Option<Field> {
    if start >= end {
        return None;
    }
    let first = tokens.get(start)?;
    let second = tokens.get(start + 1);
    if let TokenKind::Ident(name) = &first.kind
        && matches!(
            second.map(|token| &token.kind),
            Some(TokenKind::Symbol(Symbol::Assign))
        )
    {
        return Some(Field {
            key: FieldKey::Keyed(name.clone()),
            value_start: start + 2,
            value_end: end,
        });
    }
    if matches!(first.kind, TokenKind::Symbol(Symbol::LBracket)) {
        // Clave entre corchetes (`[expr] = valor`): no es posicional y no
        // interesa su valor; se ignora.
        let mut depth = 0usize;
        let mut index = start;
        while index < end {
            match tokens.get(index).map(|token| &token.kind) {
                Some(TokenKind::Symbol(Symbol::LBracket)) => depth += 1,
                Some(TokenKind::Symbol(Symbol::RBracket)) => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        index += 1;
                        break;
                    }
                }
                _ => {}
            }
            index += 1;
        }
        if matches!(
            tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Symbol(Symbol::Assign))
        ) {
            return Some(Field {
                key: FieldKey::BracketKeyed,
                value_start: index + 1,
                value_end: end,
            });
        }
        return Some(Field {
            key: FieldKey::BracketKeyed,
            value_start: end,
            value_end: end,
        });
    }
    Some(Field {
        key: FieldKey::Positional(positional),
        value_start: start,
        value_end: end,
    })
}

fn parse_table_fields(tokens: &[Token], open_index: usize, close_index: usize) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut field_start = open_index + 1;
    let mut positional = 0usize;
    let mut depth = 0usize;
    let mut index = open_index + 1;
    while index < close_index {
        let Some(token) = tokens.get(index) else {
            break;
        };
        if depth == 0
            && matches!(
                token.kind,
                TokenKind::Symbol(Symbol::Comma) | TokenKind::Symbol(Symbol::Semi)
            )
        {
            if let Some(field) = classify_field(tokens, field_start, index, positional) {
                if matches!(field.key, FieldKey::Positional(_)) {
                    positional += 1;
                }
                fields.push(field);
            }
            field_start = index + 1;
            index += 1;
            continue;
        }
        match token.kind {
            TokenKind::Symbol(Symbol::LBrace | Symbol::LParen | Symbol::LBracket) => depth += 1,
            TokenKind::Symbol(Symbol::RBrace | Symbol::RParen | Symbol::RBracket) => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        index += 1;
    }
    if let Some(field) = classify_field(tokens, field_start, close_index, positional) {
        fields.push(field);
    }
    fields
}

fn resolve_component(
    fields: &[Field],
    tokens: &[Token],
    aliases: &[&str],
    positional_index: usize,
    source: &str,
) -> Option<NumericLiteral> {
    // Si la tabla usa una clave con nombre para este componente, solo se
    // acepta su literal numérico: no se cae al índice posicional (una
    // tabla ambigua como `{ x = variable, 10, 20 }` se deja intacta).
    for alias in aliases {
        if let Some(field) = fields
            .iter()
            .find(|field| matches!(&field.key, FieldKey::Keyed(key) if key.as_str() == *alias))
        {
            return numeric_literal_from_range(tokens, field.value_start, field.value_end, source);
        }
    }
    let field = fields.iter().find(
        |field| matches!(&field.key, FieldKey::Positional(index) if *index == positional_index),
    )?;
    numeric_literal_from_range(tokens, field.value_start, field.value_end, source)
}

fn maybe_push_replacement(
    source: &str,
    literal: NumericLiteral,
    target: f32,
    replacements: &mut Vec<Replacement>,
) {
    if !target.is_finite() || literal.value == target {
        return;
    }
    let formatted = crate::inspector::format_editor_value(f64::from(target));
    let Some(original) = source.get(literal.start..literal.end) else {
        return;
    };
    if original == formatted {
        return;
    }
    replacements.push(Replacement {
        start: literal.start,
        end: literal.end,
        text: formatted,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransformGlobal {
    Position,
    Size,
    Rotation,
}

/// Reescribe los literales de los globales declarados en `transform`.
/// Devuelve `None` si no hay nada que cambiar (o no se pudo parsear).
pub fn rewrite_transform_literals(source: &str, transform: &UiTransform) -> Option<RewrittenLua> {
    if transform.is_empty() {
        return None;
    }
    let tokens = lex(source);
    let mut replacements = Vec::new();
    let mut block_depth = 0usize;
    let mut nesting = 0usize;
    for index in 0..tokens.len() {
        let Some(token) = tokens.get(index) else {
            continue;
        };
        match &token.kind {
            TokenKind::Symbol(Symbol::LBrace | Symbol::LParen | Symbol::LBracket) => nesting += 1,
            TokenKind::Symbol(Symbol::RBrace | Symbol::RParen | Symbol::RBracket) => {
                nesting = nesting.saturating_sub(1);
            }
            TokenKind::Ident(word) => match word.as_str() {
                "function" | "if" | "do" | "repeat" => block_depth += 1,
                "end" | "until" => block_depth = block_depth.saturating_sub(1),
                _ => {}
            },
            _ => {}
        }
        if block_depth != 0 || nesting != 0 {
            continue;
        }
        let TokenKind::Ident(name) = &token.kind else {
            continue;
        };
        if !TRANSFORM_NAMES.contains(&name.as_str()) {
            continue;
        }
        let kind = match name.as_str() {
            "position" => TransformGlobal::Position,
            "size" => TransformGlobal::Size,
            "rotation" => TransformGlobal::Rotation,
            _ => continue,
        };
        if !is_statement_start(&tokens, index) {
            continue;
        }
        if !matches!(
            tokens.get(index + 1).map(|token| &token.kind),
            Some(TokenKind::Symbol(Symbol::Assign))
        ) {
            continue;
        }
        let rhs = index + 2;
        match kind {
            TransformGlobal::Rotation => {
                let Some(target) = transform.rotation else {
                    continue;
                };
                let Some((literal, next_index)) = parse_numeric_at(&tokens, rhs, source) else {
                    continue;
                };
                if !ends_statement_after(&tokens, next_index.saturating_sub(1)) {
                    continue;
                }
                maybe_push_replacement(source, literal, target, &mut replacements);
            }
            TransformGlobal::Position | TransformGlobal::Size => {
                if !matches!(
                    tokens.get(rhs).map(|token| &token.kind),
                    Some(TokenKind::Symbol(Symbol::LBrace))
                ) {
                    continue;
                }
                let Some(close) = find_matching_brace(&tokens, rhs) else {
                    continue;
                };
                if !ends_statement_after(&tokens, close) {
                    continue;
                }
                let targets = match kind {
                    TransformGlobal::Position => transform.position,
                    TransformGlobal::Size => transform.size,
                    TransformGlobal::Rotation => None,
                };
                let Some(targets) = targets else {
                    continue;
                };
                if !targets[0].is_finite() || !targets[1].is_finite() {
                    continue;
                }
                let fields = parse_table_fields(&tokens, rhs, close);
                let (aliases_a, aliases_b): (&[&str], &[&str]) = match kind {
                    TransformGlobal::Position => (&["x"], &["y"]),
                    TransformGlobal::Size => (&["w", "width"], &["h", "height"]),
                    TransformGlobal::Rotation => continue,
                };
                let Some(first) = resolve_component(&fields, &tokens, aliases_a, 0, source) else {
                    continue;
                };
                let Some(second) = resolve_component(&fields, &tokens, aliases_b, 1, source) else {
                    continue;
                };
                maybe_push_replacement(source, first, targets[0], &mut replacements);
                maybe_push_replacement(source, second, targets[1], &mut replacements);
            }
        }
    }
    replacements.sort_by_key(|replacement| replacement.start);
    if replacements.is_empty() {
        return None;
    }
    let mut text = String::with_capacity(source.len());
    let mut last = 0usize;
    for replacement in &replacements {
        if replacement.start < last
            || replacement.end < replacement.start
            || replacement.end > source.len()
        {
            return None;
        }
        let Some(segment) = source.get(last..replacement.start) else {
            return None;
        };
        text.push_str(segment);
        text.push_str(&replacement.text);
        last = replacement.end;
    }
    let Some(tail) = source.get(last..) else {
        return None;
    };
    text.push_str(tail);
    if text == source {
        return None;
    }
    Some(RewrittenLua { text, replacements })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_script::UiTransform;

    fn transform(
        position: Option<[f32; 2]>,
        size: Option<[f32; 2]>,
        rotation: Option<f32>,
    ) -> UiTransform {
        UiTransform {
            position,
            size,
            rotation,
            ..Default::default()
        }
    }

    #[test]
    fn rewrites_position_size_and_rotation_literals() {
        let source = "position = { x = 1, y = 2 }\nsize = { w = 3, h = 4 }\nrotation = 45\n";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert!(
            rewritten.text.contains("position = { x = 150, y = 90 }"),
            "{}",
            rewritten.text
        );
        assert!(
            rewritten.text.contains("size = { w = 300, h = 80 }"),
            "{}",
            rewritten.text
        );
        assert!(
            rewritten.text.contains("rotation = 12.5"),
            "{}",
            rewritten.text
        );
    }

    #[test]
    fn rewrites_positional_and_alias_tables() {
        let source = "position = { 10, 20 }\nsize = { width = 30, height = 40 }\nrotation = -5\n";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(-12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert_eq!(
            rewritten.text,
            "position = { 150, 90 }\nsize = { width = 300, height = 80 }\nrotation = -12.5\n"
        );
    }

    #[test]
    fn ignores_comments_strings_and_nested_functions() {
        let source = "\
-- position = { x = 1, y = 2 }
--[[ size = { w = 3, h = 4 } ]]
local texto = \"rotation = 45\"
position = { x = 10, y = 20 }
function update(dt)
    position = { x = 1, y = 2 }
    rotation = 45
end
";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert_eq!(
            rewritten.text,
            "\
-- position = { x = 1, y = 2 }
--[[ size = { w = 3, h = 4 } ]]
local texto = \"rotation = 45\"
position = { x = 150, y = 90 }
function update(dt)
    position = { x = 1, y = 2 }
    rotation = 45
end
"
        );
    }

    #[test]
    fn leaves_source_unchanged_when_no_literals() {
        let source = "function update(dt) end\n";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        assert!(rewrite_transform_literals(source, &transform).is_none());
    }

    #[test]
    fn does_not_rewrite_non_literal_expressions() {
        let source = "\
position = { x = 10, y = 20 }
size = { w = 30, h = 40 }
rotation = 45 + angle
";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert!(rewritten.text.contains("rotation = 45 + angle"));
        assert!(rewritten.text.contains("position = { x = 150, y = 90 }"));
        assert!(rewritten.text.contains("size = { w = 300, h = 80 }"));
    }

    #[test]
    fn does_not_touch_when_values_already_match() {
        let source = "position = { x = 150.0, y = 90 }\nrotation = 45.0\n";
        let transform = transform(Some([150.0, 90.0]), None, Some(45.0));
        assert!(rewrite_transform_literals(source, &transform).is_none());
    }

    #[test]
    fn ignores_local_declarations_even_across_lines() {
        let source = "local position = { x = 1, y = 2 }\nlocal\nsize = { w = 3, h = 4 }\n";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        assert!(rewrite_transform_literals(source, &transform).is_none());
    }

    #[test]
    fn skips_ambiguous_or_non_literal_tables() {
        let source = "\
position = { x = variable, 10, 20 }
size = { width = 30, height = 40 }
";
        let transform = transform(Some([150.0, 90.0]), Some([300.0, 80.0]), Some(12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert_eq!(
            rewritten.text,
            "\
position = { x = variable, 10, 20 }
size = { width = 300, height = 80 }
"
        );
    }

    #[test]
    fn ignores_long_strings_and_long_comments() {
        let source = "\
--[==[ position = { x = 1, y = 2 } ]==]
local texto = [[ rotation = 45 ]]
position = { 10, 20 }
";
        let transform = transform(Some([150.0, 90.0]), None, Some(12.5));
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        assert_eq!(
            rewritten.text,
            "\
--[==[ position = { x = 1, y = 2 } ]==]
local texto = [[ rotation = 45 ]]
position = { 150, 90 }
"
        );
    }

    #[test]
    fn maps_char_index_after_replacements() {
        let source = "position = { x = 1, y = 2 }\nrotation = 5\n";
        let transform = transform(Some([150.0, 90.0]), None, None);
        let rewritten = rewrite_transform_literals(source, &transform).expect("reescribe");
        let cursor_before = source
            .chars()
            .position(|character| character == 'r')
            .expect("rotación");
        let mapped = rewritten.map_char_index(source, cursor_before);
        let text: String = rewritten.text.chars().collect();
        let mapped_char = text.chars().nth(mapped).expect("índice válido");
        assert_eq!(mapped_char, 'r', "el cursor sigue al inicio de rotation");
        assert_eq!(mapped, cursor_before + 3);
    }
}
