//! tscircuit `.tsx` source, read as literal JSX when no built Circuit JSON exists.

use super::{Board, Part, named_values, nonempty, observed_price};
use std::collections::BTreeMap;

// A literal JSX reader. Tokenizing comments, strings, and balanced attribute
// expressions keeps JSX-looking text inside those constructs out of the BOM.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token<'a> {
    Word(&'a str),
    Text(String),
    Punct(char),
    Template,
}

pub(super) fn jsx_tokens(content: &str) -> Result<Vec<Token<'_>>, String> {
    let mut chars = content.char_indices().peekable();
    let mut tokens = Vec::new();
    while let Some((start, ch)) = chars.next() {
        let mut following = |ch| chars.peek().is_some_and(|&(_, next)| next == ch);
        match ch {
            ch if ch.is_whitespace() => {}
            '/' if following('/') => while chars.next().is_some_and(|(_, ch)| ch != '\n') {},
            '/' if following('*') => {
                chars.next();
                loop {
                    let (_, ch) = chars.next().ok_or("unterminated TSX block comment")?;
                    if ch == '*' && chars.peek().is_some_and(|&(_, ch)| ch == '/') {
                        chars.next();
                        break;
                    }
                }
            }
            '"' | '\'' | '\x60' => {
                let mut value = String::new();
                let mut interpolated = false;
                loop {
                    let (_, next) = chars.next().ok_or("unterminated TSX string")?;
                    if next == ch {
                        break;
                    }
                    if ch == '\x60' && next == '$' && chars.peek().is_some_and(|&(_, ch)| ch == '{') {
                        interpolated = true;
                    }
                    if next != '\\' {
                        value.push(next);
                    } else {
                        let (_, escaped) = chars.next().ok_or("unterminated TSX escape")?;
                        match escaped {
                            'n' => value.push('\n'),
                            'r' => value.push('\r'),
                            't' => value.push('\t'),
                            '\n' => {}
                            ch => value.push(ch),
                        }
                    }
                }
                tokens.push(if interpolated { Token::Template } else { Token::Text(value) });
            }
            ch if ch.is_alphanumeric() || matches!(ch, '_' | '$') => {
                let is_number = ch.is_ascii_digit();
                while chars.peek().is_some_and(|&(_, next)| next.is_alphanumeric() || matches!(next, '_' | '$') || is_number && next == '.') {
                    chars.next();
                }
                let end = chars.peek().map_or(content.len(), |&(offset, _)| offset);
                tokens.push(Token::Word(&content[start..end]));
            }
            ch => tokens.push(Token::Punct(ch)),
        }
    }
    Ok(tokens)
}

fn expression_end(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let mut ends = Vec::new();
    for (offset, token) in tokens[start..].iter().enumerate() {
        match token {
            Token::Punct('{') => ends.push('}'),
            Token::Punct('[') => ends.push(']'),
            Token::Punct('(') => ends.push(')'),
            Token::Punct(ch @ ('}' | ']' | ')')) if ends.last() != Some(ch) => return None,
            Token::Punct('}' | ']' | ')') => {
                ends.pop();
            }
            _ => {}
        }
        if ends.is_empty() {
            return Some(start + offset + 1);
        }
    }
    None
}

fn jsx_attributes<'a>(tokens: &'a [Token<'a>], mut cursor: usize) -> Result<(BTreeMap<&'a str, &'a [Token<'a>]>, usize), String> {
    let mut attrs = BTreeMap::new();
    while let Some(token) = tokens.get(cursor) {
        match token {
            Token::Punct('>') => return Ok((attrs, cursor + 1)),
            Token::Punct('{') => cursor = expression_end(tokens, cursor).ok_or("unbalanced TSX spread attribute")?,
            Token::Word(key) if tokens.get(cursor + 1) == Some(&Token::Punct('=')) => {
                cursor += 2;
                let end = match tokens.get(cursor) {
                    Some(Token::Punct('{')) => expression_end(tokens, cursor).ok_or("unbalanced TSX attribute expression")?,
                    Some(Token::Text(_)) => cursor + 1,
                    _ => return Err(format!("invalid JSX value for {key}")),
                };
                let value = if tokens[cursor] == Token::Punct('{') { &tokens[cursor + 1..end - 1] } else { &tokens[cursor..end] };
                attrs.insert(*key, value);
                cursor = end;
            }
            _ => cursor += 1,
        }
    }
    Err("unterminated TSX opening tag".to_owned())
}

fn jsx_literal(tokens: &[Token<'_>]) -> Option<String> {
    match tokens {
        [Token::Text(value)] => nonempty(value).map(str::to_owned),
        [Token::Word(value)] if value.parse::<f64>().is_ok() => Some((*value).to_owned()),
        [Token::Punct('-'), Token::Word(value)] if value.parse::<f64>().is_ok() => Some(format!("-{value}")),
        _ => None,
    }
}

fn jsx_suppliers(tokens: &[Token<'_>], part: &mut Part) {
    let [Token::Punct('{'), fields @ .., Token::Punct('}')] = tokens else { return };
    let mut cursor = 0;
    while cursor + 2 < fields.len() {
        let key = match &fields[cursor] {
            Token::Word(key) => *key,
            Token::Text(key) => key,
            _ => {
                cursor += 1;
                continue;
            }
        };
        if fields[cursor + 1] != Token::Punct(':') {
            cursor += 1;
            continue;
        }
        let start = cursor + 2;
        if fields[start] == Token::Punct('[') {
            let Some(end) = expression_end(fields, start) else { break };
            for sku in fields[start + 1..end - 1].split(|token| token == &Token::Punct(',')).filter_map(jsx_literal) {
                part.add_supplier(key, &sku);
            }
            cursor = end;
        } else {
            if let Some(sku) = jsx_literal(&fields[start..start + 1]) {
                part.add_supplier(key, &sku);
            }
            cursor = start + 1;
        }
    }
}

pub(super) fn parse_tsx(content: &str) -> Result<(Vec<Board>, Vec<Part>), String> {
    let tokens = jsx_tokens(content)?;
    let mut boards = Vec::new();
    let mut parts = Vec::new();
    let mut cursor = 0;
    while cursor + 1 < tokens.len() {
        let (Token::Punct('<'), Token::Word(kind)) = (&tokens[cursor], &tokens[cursor + 1]) else {
            cursor += 1;
            continue;
        };
        if !matches!(
            *kind,
            "board"
                | "resistor"
                | "capacitor"
                | "inductor"
                | "led"
                | "diode"
                | "mosfet"
                | "transistor"
                | "chip"
                | "pinheader"
                | "pushbutton"
                | "switch"
                | "connector"
                | "component"
                | "testpoint"
        ) || matches!(tokens.get(cursor + 2), Some(Token::Punct('.' | ':' | '-')))
        {
            cursor += 1;
            continue;
        }
        let (attrs, end) = jsx_attributes(&tokens, cursor + 2)?;
        cursor = end;
        let read = |name| attrs.get(name).and_then(|tokens| jsx_literal(tokens));
        if *kind == "board" {
            boards.push(Board::new(
                read("name"),
                read("width").as_deref(),
                read("height").as_deref(),
                read("thickness").as_deref(),
                read("numLayers").or_else(|| read("layers")).as_deref(),
            )?);
            continue;
        }
        let description = named_values([
            read("resistance"),
            read("capacitance"),
            read("inductance"),
            read("displayValue"),
            read("value"),
            read("color"),
            read("channelType").map(|channel| format!("{channel}-channel")),
            read("mosfetMode"),
            read("type"),
            read("pinCount").map(|count| format!("{count}-pin")),
            read("pitch"),
        ]);
        let name = read("name");
        let currency = read("currency").or_else(|| read("priceCurrency"));
        let price = read("unitPriceUsd")
            .and_then(|amount| observed_price(&amount, Some("USD"), None))
            .or_else(|| read("unitPrice").and_then(|amount| observed_price(&amount, currency.as_deref(), None)));
        let mut part = Part {
            kind: (*kind).to_owned(),
            description,
            manufacturer: read("manufacturer"),
            mpn: read("manufacturerPartNumber"),
            footprint: read("footprint"),
            anonymous_quantity: usize::from(name.is_none()),
            designators: name.into_iter().collect(),
            price,
            ..Part::default()
        };
        if let Some(suppliers) = attrs.get("supplierPartNumbers") {
            jsx_suppliers(suppliers, &mut part);
        }
        parts.push(part);
    }
    if boards.is_empty() && parts.is_empty() {
        return Err("no supported JSX board or component tags found".to_owned());
    }
    Ok((boards, parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcb::{Format, group_parts};
    use std::path::Path;

    #[test]
    fn tsx_reads_literal_supplier_props_and_ignores_commented_components() {
        let (boards, parts) = parse_tsx(
            r#"
                const text = '<resistor name="WRONG" />';
                export default () => <board width={20} height={"0.5in"} layers={4}>
                  {/* <resistor name="WRONG" /> */}
                  <chip name={'U1'} footprint="sot23" manufacturerPartNumber="ABC-1"
                    pinLabels={{pin1: "A > B"}}
                    supplierPartNumbers={{"jlcpcb": ["C123", "C456"], digikey: ["A/B-ND"]}}
                  />
                  <diode name="D1" supplierPartNumbers={{mouser: ["123-A B"]}} />
                </board>;
            "#,
        )
        .unwrap();
        assert_eq!((boards[0].width, boards[0].height, boards[0].layers), (20.0, 12.7, 4));
        let items = group_parts(parts, Path::new("controller.tsx"), Format::Tsx);
        assert_eq!(items.len(), 2);
        let chip = items.iter().find(|item| item.designators == ["U1"]).unwrap();
        assert_eq!(chip.sku.as_deref(), Some("C123"));
        assert_eq!(chip.mpn.as_deref(), Some("ABC-1"));
        assert_eq!(chip.alternate_suppliers.len(), 2);
        let diode = items.iter().find(|item| item.designators == ["D1"]).unwrap();
        assert_eq!(diode.vendor, "Mouser");
        assert!(diode.lookup_url.as_deref().unwrap().ends_with("123-A%20B"));
    }
}
