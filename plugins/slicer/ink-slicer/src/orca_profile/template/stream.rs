use super::env::TemplateEnv;
use super::eval::eval_expr;
use crate::error::{Result, SlicerError};
use std::fmt::Write;

#[derive(Debug)]
pub(super) enum Node {
    Text(String),
    Bracket(String),
    Expr(String),
    If {
        branches: Vec<(String, Vec<Node>)>,
        else_branch: Vec<Node>,
    },
}

enum Directive {
    If(String),
    Elsif(String),
    Else,
    Endif,
    Expr(String),
}

fn classify_brace(raw: &str) -> Directive {
    let s = raw.trim();
    if s == "else" {
        return Directive::Else;
    }
    if s == "endif" {
        return Directive::Endif;
    }
    if let Some(rest) = strip_directive_kw(s, "if") {
        return Directive::If(rest.to_string());
    }
    if let Some(rest) = strip_directive_kw(s, "elsif").or_else(|| strip_directive_kw(s, "elif")) {
        return Directive::Elsif(rest.to_string());
    }
    Directive::Expr(s.to_string())
}

/// Match `kw` at the start of `s` only when followed by whitespace, `(`, or `!` (so identifiers
/// like `if_flag` are never misclassified as `if`).
fn strip_directive_kw<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    let next = rest.chars().next()?;
    if next.is_whitespace() || next == '(' || next == '!' {
        Some(rest.trim())
    } else {
        None
    }
}

pub(super) fn parse_template(input: &str) -> Result<Vec<Node>> {
    struct IfFrame {
        branches: Vec<(String, Vec<Node>)>,
        in_else: bool,
        else_branch: Vec<Node>,
    }

    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut root: Vec<Node> = Vec::new();
    let mut stack: Vec<IfFrame> = Vec::new();

    let push_node = |node: Node, root: &mut Vec<Node>, stack: &mut [IfFrame]| {
        if let Some(top) = stack.last_mut() {
            if top.in_else {
                top.else_branch.push(node);
            } else if let Some((_, body)) = top.branches.last_mut() {
                body.push(node);
            }
        } else {
            root.push(node);
        }
    };

    let mut text_start = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'{' => {
                if pos > text_start {
                    push_node(
                        Node::Text(input[text_start..pos].to_string()),
                        &mut root,
                        &mut stack,
                    );
                }
                let close = find_matching_brace(input, pos)?;
                let inner = &input[pos + 1..close];
                match classify_brace(inner) {
                    Directive::If(cond) => {
                        if cond.is_empty() {
                            return Err(SlicerError::InvalidConfig(
                                "empty condition in G-code template `{if}`".into(),
                            ));
                        }
                        stack.push(IfFrame {
                            branches: vec![(cond, Vec::new())],
                            in_else: false,
                            else_branch: Vec::new(),
                        });
                    }
                    Directive::Elsif(cond) => {
                        let top = stack.last_mut().ok_or_else(|| {
                            SlicerError::InvalidConfig(
                                "G-code template `{elsif}` without matching `{if}`".into(),
                            )
                        })?;
                        if top.in_else {
                            return Err(SlicerError::InvalidConfig(
                                "G-code template `{elsif}` after `{else}`".into(),
                            ));
                        }
                        if cond.is_empty() {
                            return Err(SlicerError::InvalidConfig(
                                "empty condition in G-code template `{elsif}`".into(),
                            ));
                        }
                        top.branches.push((cond, Vec::new()));
                    }
                    Directive::Else => {
                        let top = stack.last_mut().ok_or_else(|| {
                            SlicerError::InvalidConfig(
                                "G-code template `{else}` without matching `{if}`".into(),
                            )
                        })?;
                        if top.in_else {
                            return Err(SlicerError::InvalidConfig(
                                "duplicate `{else}` in G-code template".into(),
                            ));
                        }
                        top.in_else = true;
                    }
                    Directive::Endif => {
                        let frame = stack.pop().ok_or_else(|| {
                            SlicerError::InvalidConfig(
                                "G-code template `{endif}` without matching `{if}`".into(),
                            )
                        })?;
                        push_node(
                            Node::If {
                                branches: frame.branches,
                                else_branch: frame.else_branch,
                            },
                            &mut root,
                            &mut stack,
                        );
                    }
                    Directive::Expr(expr) => {
                        if expr.is_empty() {
                            return Err(SlicerError::InvalidConfig(
                                "empty `{}` expression in G-code template".into(),
                            ));
                        }
                        push_node(Node::Expr(expr), &mut root, &mut stack);
                    }
                }
                pos = close + 1;
                text_start = pos;
            }
            b'}' => {
                // Stray `}` outside `{...}`: keep as text so code-side post-scan rejects it
                // (while comments remain safe if a comment has literal prose).
                pos += 1;
            }
            b'[' => {
                if let Some(close) = find_matching_bracket(input, pos) {
                    if pos > text_start {
                        push_node(
                            Node::Text(input[text_start..pos].to_string()),
                            &mut root,
                            &mut stack,
                        );
                    }
                    let inner = input[pos + 1..close].trim().to_string();
                    push_node(Node::Bracket(inner), &mut root, &mut stack);
                    pos = close + 1;
                    text_start = pos;
                } else {
                    // Unclosed `[` on this line: leave in text; fail-closed post-scan rejects if in code.
                    pos += 1;
                }
            }
            _ => {
                pos += 1;
            }
        }
    }

    if text_start < bytes.len() {
        push_node(
            Node::Text(input[text_start..].to_string()),
            &mut root,
            &mut stack,
        );
    }

    if !stack.is_empty() {
        return Err(SlicerError::InvalidConfig(format!(
            "unclosed `{{if}}` block in G-code template ({} missing `{{endif}}`)",
            stack.len()
        )));
    }

    Ok(root)
}

/// Find the closing `}` for the `{` at `start`, respecting string literals `"..."`/`'...'`
/// and regex literals `/.../` immediately following `=~` or `!~`.
fn find_matching_brace(input: &str, start: usize) -> Result<usize> {
    let bytes = input.as_bytes();
    let mut i = start + 1;
    let mut expect_regex = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' || (expect_regex && b == b'/') {
            let delim = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == delim {
                    i += 1;
                    break;
                }
                i += 1;
            }
            expect_regex = false;
            continue;
        }
        if b == b'}' {
            return Ok(i);
        }
        if (b == b'=' || b == b'!') && i + 1 < bytes.len() && bytes[i + 1] == b'~' {
            expect_regex = true;
            i += 2;
            continue;
        }
        if !b.is_ascii_whitespace() {
            expect_regex = false;
        }
        i += 1;
    }
    Err(SlicerError::InvalidConfig(
        "unclosed `{` in G-code template".into(),
    ))
}

/// Find the matching `]` for `[` on the same line, supporting nested `[a[b]]`.
fn find_matching_bracket(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' | b'\r' => return None,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(super) fn eval_nodes(
    nodes: &[Node],
    env: &TemplateEnv<'_>,
    out: &mut String,
    in_comment: &mut bool,
) -> Result<()> {
    for node in nodes {
        match node {
            Node::Text(s) => {
                append_tracking_comment(out, s, in_comment);
            }
            Node::Bracket(inner) => match eval_expr(inner, env).and_then(|v| env.render(&v)) {
                Ok(text) => append_tracking_comment(out, &text, in_comment),
                Err(_) if *in_comment => {
                    // Preserve literal unit brackets such as `[mm]` inside comments.
                    let _ = write!(out, "[{inner}]");
                }
                Err(e) => return Err(e),
            },
            Node::Expr(expr) => match eval_expr(expr, env).and_then(|v| env.render(&v)) {
                Ok(text) => append_tracking_comment(out, &text, in_comment),
                Err(_) if *in_comment => {
                    let _ = write!(out, "{{{expr}}}");
                }
                Err(e) => return Err(e),
            },
            Node::If {
                branches,
                else_branch,
            } => {
                let mut matched = false;
                for (cond, body) in branches {
                    if eval_expr(cond, env)?.as_bool() {
                        eval_nodes(body, env, out, in_comment)?;
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    eval_nodes(else_branch, env, out, in_comment)?;
                }
            }
        }
    }
    Ok(())
}

fn append_tracking_comment(out: &mut String, text: &str, in_comment: &mut bool) {
    for ch in text.chars() {
        if ch == '\n' {
            *in_comment = false;
        } else if ch == ';' {
            *in_comment = true;
        }
        out.push(ch);
    }
}
