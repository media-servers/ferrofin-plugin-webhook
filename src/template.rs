//! Minimal Handlebars-compatible renderer, std only (no external crates).
//!
//! Supports the subset the Jellyfin webhook plugin documents:
//!   {{Var}}            HTML-escaped variable        {{{Var}}}  raw variable
//!   {{#if_equals a b}}..{{else}}..{{/if_equals}}    case-insensitive compare
//!   {{#if_exist a}}..{{else}}..{{/if_exist}}        non-empty check
//!   {{#if a}} / {{#unless a}}                        truthiness
//!   {{link_to url text}}  {{url_encode x}}  {{json_encode x}}
//!   sub-expressions like {{link_to (url_encode Name) "text"}}, {{! comments }}
//!
//! Not supported: {{#each}}, partials, nested paths (variables are a flat map).

use std::collections::HashMap;

pub type Vars = HashMap<String, String>;

// ---------------------------------------------------------------- lexing

enum Piece {
    Text(String),
    Tag { body: String, raw: bool },
}

fn lex(src: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        if start > 0 {
            out.push(Piece::Text(rest[..start].to_string()));
        }
        let after = &rest[start..];
        let (open, close, raw) = if after.starts_with("{{{") {
            ("{{{", "}}}", true)
        } else {
            ("{{", "}}", false)
        };
        let inner = &after[open.len()..];
        match inner.find(close) {
            Some(end) => {
                out.push(Piece::Tag { body: inner[..end].trim().to_string(), raw });
                rest = &inner[end + close.len()..];
            }
            None => {
                // Unterminated tag: keep it as literal text.
                out.push(Piece::Text(after.to_string()));
                return out;
            }
        }
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest.to_string()));
    }
    out
}

/// Split on whitespace, keeping "quoted strings" and (parenthesised groups) whole.
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// --------------------------------------------------------------- parsing

enum Node {
    Text(String),
    Expr { tokens: Vec<String>, raw: bool },
    Block { name: String, args: Vec<String>, then: Vec<Node>, other: Vec<Node> },
}

struct Frame {
    name: String,
    args: Vec<String>,
    then: Vec<Node>,
    other: Vec<Node>,
    in_else: bool,
}

impl Frame {
    fn into_node(self) -> Node {
        Node::Block { name: self.name, args: self.args, then: self.then, other: self.other }
    }
}

fn push_node(root: &mut Vec<Node>, stack: &mut Vec<Frame>, n: Node) {
    match stack.last_mut() {
        Some(f) if f.in_else => f.other.push(n),
        Some(f) => f.then.push(n),
        None => root.push(n),
    }
}

fn parse(pieces: Vec<Piece>) -> Vec<Node> {
    let mut root = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    for p in pieces {
        match p {
            Piece::Text(t) => push_node(&mut root, &mut stack, Node::Text(t)),
            Piece::Tag { body, raw } => {
                if body.starts_with('!') {
                    continue;
                }
                if let Some(b) = body.strip_prefix('#') {
                    let mut toks = tokenize(b);
                    if toks.is_empty() {
                        continue;
                    }
                    let name = toks.remove(0);
                    stack.push(Frame { name, args: toks, then: vec![], other: vec![], in_else: false });
                } else if body == "else" || body == "^" {
                    if let Some(f) = stack.last_mut() {
                        f.in_else = true;
                    }
                } else if body.starts_with('/') {
                    if let Some(f) = stack.pop() {
                        let n = f.into_node();
                        push_node(&mut root, &mut stack, n);
                    }
                } else {
                    let toks = tokenize(&body);
                    if !toks.is_empty() {
                        push_node(&mut root, &mut stack, Node::Expr { tokens: toks, raw });
                    }
                }
            }
        }
    }
    // Close any blocks the author forgot to close.
    while let Some(f) = stack.pop() {
        let n = f.into_node();
        push_node(&mut root, &mut stack, n);
    }
    root
}

// ------------------------------------------------------------ evaluation

fn eval_arg(tok: &str, vars: &Vars) -> String {
    let t = tok.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        return t[1..t.len() - 1].to_string();
    }
    if t.len() >= 2 && t.starts_with('(') && t.ends_with(')') {
        return eval_call(&tokenize(&t[1..t.len() - 1]), vars);
    }
    vars.get(t).cloned().unwrap_or_default()
}

fn eval_call(toks: &[String], vars: &Vars) -> String {
    let Some(first) = toks.first() else { return String::new() };
    let arg = |i: usize| toks.get(i + 1).map(|t| eval_arg(t, vars)).unwrap_or_default();
    match first.as_str() {
        "url_encode" => url_encode(&arg(0)),
        "json_encode" => json_escape(&arg(0)),
        "link_to" => format!("<a href=\"{}\">{}</a>", arg(0), arg(1)),
        _ => eval_arg(first, vars),
    }
}

fn truthy(s: &str) -> bool {
    !(s.is_empty() || s.eq_ignore_ascii_case("false") || s == "0")
}

fn render_nodes(nodes: &[Node], vars: &Vars, out: &mut String) {
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Expr { tokens, raw } => {
                let v = eval_call(tokens, vars);
                let helper = matches!(tokens[0].as_str(), "link_to" | "url_encode" | "json_encode");
                if *raw || helper {
                    out.push_str(&v);
                } else {
                    out.push_str(&html_escape(&v));
                }
            }
            Node::Block { name, args, then, other } => {
                let a = |i: usize| args.get(i).map(|t| eval_arg(t, vars)).unwrap_or_default();
                let cond = match name.as_str() {
                    "if_equals" => a(0).eq_ignore_ascii_case(&a(1)),
                    "if_exist" => !a(0).is_empty(),
                    "if" => truthy(&a(0)),
                    "unless" => !truthy(&a(0)),
                    _ => false,
                };
                render_nodes(if cond { then } else { other }, vars, out);
            }
        }
    }
}

pub fn render(template: &str, vars: &Vars) -> String {
    let nodes = parse(lex(template));
    let mut out = String::new();
    render_nodes(&nodes, vars, &mut out);
    out
}

// --------------------------------------------------------------- helpers

pub fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#x27;"),
            _ => o.push(c),
        }
    }
    o
}

pub fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Escapes for use INSIDE a JSON string (no surrounding quotes added).
pub fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// Unix seconds -> `YYYY-MM-DDTHH:MM:SSZ` (UTC). Howard Hinnant's civil-from-days.
pub fn format_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// 100 ns ticks -> `hh:mm:ss`.
pub fn ticks_to_hms(ticks: i64) -> String {
    let s = ticks.max(0) / 10_000_000;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// Adds `<base>00` and `<base>000` zero-padded variants when `<base>` is numeric.
pub fn pad_num(vars: &mut Vars, base: &str) {
    if let Some(n) = vars.get(base).and_then(|s| s.trim().parse::<i64>().ok()) {
        vars.insert(format!("{base}00"), format!("{n:02}"));
        vars.insert(format!("{base}000"), format!("{n:03}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vars {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn substitutes_and_escapes() {
        let v = vars(&[("Name", "Tom & Jerry")]);
        assert_eq!(render("{{Name}}", &v), "Tom &amp; Jerry");
        assert_eq!(render("{{{Name}}}", &v), "Tom & Jerry");
    }

    #[test]
    fn if_equals_is_case_insensitive_with_else() {
        let v = vars(&[("ItemType", "movie")]);
        let t = "{{#if_equals ItemType \"Movie\"}}M{{else}}other{{/if_equals}}";
        assert_eq!(render(t, &v), "M");
        assert_eq!(render(t, &vars(&[("ItemType", "Episode")])), "other");
    }

    #[test]
    fn if_exist_and_missing_vars() {
        let v = vars(&[("A", "x")]);
        assert_eq!(render("{{#if_exist A}}yes{{/if_exist}}", &v), "yes");
        assert_eq!(render("{{#if_exist B}}yes{{else}}no{{/if_exist}}", &v), "no");
        assert_eq!(render("[{{Missing}}]", &v), "[]");
    }

    #[test]
    fn helpers() {
        let v = vars(&[("Name", "a b\n\"c\"")]);
        assert_eq!(render("{{url_encode Name}}", &v), "a%20b%0A%22c%22");
        assert_eq!(render("{{json_encode Name}}", &v), "a b\\n\\\"c\\\"");
        assert_eq!(
            render("{{link_to \"http://x\" Name}}", &vars(&[("Name", "n")])),
            "<a href=\"http://x\">n</a>"
        );
        assert_eq!(render("{{link_to (url_encode Name) \"t\"}}", &vars(&[("Name", "a b")])), "<a href=\"a%20b\">t</a>");
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(ticks_to_hms(36_000_000_000), "01:00:00");
    }
}
