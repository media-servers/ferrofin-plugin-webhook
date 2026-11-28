//! Minimal Handlebars-compatible renderer, std only (no external crates).
//!
//! Supports the subset used by Jellyfin/Ferrofin webhook templates:
//!   {{Var}}            escaped variable (HTML in Html mode, JSON in Json mode, raw in Plain mode)
//!   {{{Var}}}          raw variable (still JSON-string-escaped in Json mode so JSON stays valid)
//!   {{#if_equals a b}}..{{else}}..{{/if_equals}}        case-insensitive compare
//!   {{#if_not_equals a b}}..{{else}}..{{/if_not_equals}}
//!   {{#if_exist a}}..{{else}}..{{/if_exist}}            non-empty check
//!   {{#if a}} / {{#unless a}}                           truthiness
//!   {{else if ...}} / {{else if_equals ...}}            chained branches
//!   {{link_to url text}}  {{url_encode x}}  {{json_encode x}}  {{html_encode x}}
//!   sub-expressions like {{link_to (url_encode Name) "text"}}
//!   {{! comments }}, {{!-- comments --}}, {{~ ... ~}} whitespace control
//!
//! Not supported: {{#each}}, partials, nested paths (variables are a flat map).

use std::collections::HashMap;

pub type Vars = HashMap<String, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EscapeMode {
    Html,
    Plain,
    Json,
}

// ---------------------------------------------------------------- lexing

enum Piece {
    Text(String),
    Tag { body: String, raw: bool },
}

fn trim_end_ws(s: &mut String) {
    let trimmed_len = s.trim_end().len();
    s.truncate(trimmed_len);
}

fn lex(src: &str) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut rest = src;
    let mut trim_next_leading = false;

    while let Some(start) = rest.find("{{") {
        if start > 0 {
            let mut text = rest[..start].to_string();
            if trim_next_leading {
                text = text.trim_start().to_string();
                trim_next_leading = false;
            }
            if !text.is_empty() {
                out.push(Piece::Text(text));
            }
        } else {
            trim_next_leading = false;
        }

        let after = &rest[start..];

        // Handlebars block comment {{!-- ... --}}
        if let Some(comment_inner) = after.strip_prefix("{{!--") {
            match comment_inner.find("--}}") {
                Some(end) => {
                    rest = &comment_inner[end + 4..];
                    continue;
                }
                None => {
                    out.push(Piece::Text(after.to_string()));
                    return out;
                }
            }
        }

        let (open, close, raw) = if after.starts_with("{{{") {
            ("{{{", "}}}", true)
        } else {
            ("{{", "}}", false)
        };
        let inner = &after[open.len()..];
        match inner.find(close) {
            Some(end) => {
                let mut body = inner[..end].trim();
                if let Some(stripped) = body.strip_prefix('~') {
                    if let Some(Piece::Text(prev)) = out.last_mut() {
                        trim_end_ws(prev);
                    }
                    body = stripped.trim_start();
                }
                if let Some(stripped) = body.strip_suffix('~') {
                    trim_next_leading = true;
                    body = stripped.trim_end();
                }
                out.push(Piece::Tag { body: body.to_string(), raw });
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
        let text = if trim_next_leading { rest.trim_start().to_string() } else { rest.to_string() };
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
    }
    out
}

/// Split on whitespace, keeping "quoted strings" (with backslash escapes) and (parenthesised groups) whole.
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0usize;
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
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
    chained: bool,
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

fn pop_frame(root: &mut Vec<Node>, stack: &mut Vec<Frame>) {
    while let Some(f) = stack.pop() {
        let was_chained = f.chained;
        let n = f.into_node();
        push_node(root, stack, n);
        if !was_chained {
            break;
        }
    }
}

fn parse(pieces: Vec<Piece>) -> Vec<Node> {
    let mut root = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    for p in pieces {
        match p {
            Piece::Text(t) => push_node(&mut root, &mut stack, Node::Text(t)),
            Piece::Tag { body, raw } => {
                if body.starts_with('!') || body.is_empty() {
                    continue;
                }
                if let Some(b) = body.strip_prefix('#') {
                    let mut toks = tokenize(b);
                    if toks.is_empty() {
                        continue;
                    }
                    let name = toks.remove(0);
                    stack.push(Frame {
                        name,
                        args: toks,
                        then: vec![],
                        other: vec![],
                        in_else: false,
                        chained: false,
                    });
                } else if body == "else" || body == "^" {
                    if let Some(f) = stack.last_mut() {
                        f.in_else = true;
                    }
                } else if let Some(else_rest) = body.strip_prefix("else ").or_else(|| body.strip_prefix("else\t")) {
                    let mut toks = tokenize(else_rest);
                    if let Some(f) = stack.last_mut() {
                        f.in_else = true;
                    }
                    if !toks.is_empty() {
                        let name = toks.remove(0);
                        stack.push(Frame {
                            name,
                            args: toks,
                            then: vec![],
                            other: vec![],
                            in_else: false,
                            chained: true,
                        });
                    }
                } else if body.starts_with('/') {
                    pop_frame(&mut root, &mut stack);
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
    while !stack.is_empty() {
        pop_frame(&mut root, &mut stack);
    }
    root
}

// ------------------------------------------------------------ evaluation

fn unquote(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn eval_arg(tok: &str, vars: &Vars) -> String {
    let t = tok.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        return unquote(&t[1..t.len() - 1]);
    }
    if t.len() >= 2 && t.starts_with('(') && t.ends_with(')') {
        return eval_call(&tokenize(&t[1..t.len() - 1]), vars).0;
    }
    if let Some(val) = vars.get(t) {
        return val.clone();
    }
    if t.eq_ignore_ascii_case("true") {
        return "true".to_string();
    }
    if t.eq_ignore_ascii_case("false") {
        return "false".to_string();
    }
    if t.eq_ignore_ascii_case("null") {
        return String::new();
    }
    if t.parse::<f64>().is_ok() {
        return t.to_string();
    }
    String::new()
}

/// Returns `(rendered_value, already_escaped)`.
fn eval_call(toks: &[String], vars: &Vars) -> (String, bool) {
    let Some(first) = toks.first() else { return (String::new(), false) };
    let arg = |i: usize| toks.get(i + 1).map(|t| eval_arg(t, vars)).unwrap_or_default();
    match first.as_str() {
        "url_encode" => (url_encode(&arg(0)), true),
        "json_encode" => (json_escape(&arg(0)), true),
        "html_encode" => (html_escape(&arg(0)), true),
        "link_to" => (format!("<a href=\"{}\">{}</a>", arg(0), arg(1)), true),
        _ => (eval_arg(first, vars), false),
    }
}

fn truthy(s: &str) -> bool {
    !(s.is_empty() || s.eq_ignore_ascii_case("false") || s == "0")
}

fn render_nodes(nodes: &[Node], vars: &Vars, mode: EscapeMode, out: &mut String) {
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Expr { tokens, raw } => {
                let (v, helper) = eval_call(tokens, vars);
                if helper {
                    out.push_str(&v);
                } else {
                    match mode {
                        EscapeMode::Html => {
                            if *raw {
                                out.push_str(&v);
                            } else {
                                out.push_str(&html_escape(&v));
                            }
                        }
                        EscapeMode::Plain => out.push_str(&v),
                        EscapeMode::Json => out.push_str(&json_escape(&v)),
                    }
                }
            }
            Node::Block { name, args, then, other } => {
                let a = |i: usize| args.get(i).map(|t| eval_arg(t, vars)).unwrap_or_default();
                let cond = match name.as_str() {
                    "if_equals" => a(0).eq_ignore_ascii_case(&a(1)),
                    "if_not_equals" => !a(0).eq_ignore_ascii_case(&a(1)),
                    "if_exist" => !a(0).is_empty(),
                    "if" => truthy(&a(0)),
                    "unless" => !truthy(&a(0)),
                    _ => false,
                };
                render_nodes(if cond { then } else { other }, vars, mode, out);
            }
        }
    }
}

pub fn render_with_mode(template: &str, vars: &Vars, mode: EscapeMode) -> String {
    let nodes = parse(lex(template));
    let mut out = String::new();
    render_nodes(&nodes, vars, mode, &mut out);
    out
}

pub fn render(template: &str, vars: &Vars) -> String {
    render_with_mode(template, vars, EscapeMode::Html)
}

pub fn render_plain(template: &str, vars: &Vars) -> String {
    render_with_mode(template, vars, EscapeMode::Plain)
}

pub fn render_json(template: &str, vars: &Vars) -> String {
    render_with_mode(template, vars, EscapeMode::Json)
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
        assert_eq!(render_plain("{{Name}}", &v), "Tom & Jerry");
    }

    #[test]
    fn if_equals_is_case_insensitive_with_else() {
        let v = vars(&[("ItemType", "movie")]);
        let t = "{{#if_equals ItemType \"Movie\"}}M{{else}}other{{/if_equals}}";
        assert_eq!(render(t, &v), "M");
        assert_eq!(render(t, &vars(&[("ItemType", "Episode")])), "other");
    }

    #[test]
    fn unquoted_bool_and_number_literals() {
        let t = "{{#if_equals PlayedToCompletion true}}done{{else}}stopped{{/if_equals}}";
        assert_eq!(render_plain(t, &vars(&[("PlayedToCompletion", "true")])), "done");
        assert_eq!(render_plain(t, &vars(&[("PlayedToCompletion", "false")])), "stopped");
        assert_eq!(render_plain(t, &vars(&[])), "stopped");

        let n = "{{#if_equals SeasonNumber 1}}S1{{else}}S?{{/if_equals}}";
        assert_eq!(render_plain(n, &vars(&[("SeasonNumber", "1")])), "S1");
    }

    #[test]
    fn else_if_chain_and_if_not_equals() {
        let t = "{{#if_equals A 'x'}}1{{else if_equals A 'y'}}2{{else}}3{{/if_equals}}";
        assert_eq!(render_plain(t, &vars(&[("A", "x")])), "1");
        assert_eq!(render_plain(t, &vars(&[("A", "y")])), "2");
        assert_eq!(render_plain(t, &vars(&[("A", "z")])), "3");
        assert_eq!(
            render_plain("{{#if_not_equals A 'x'}}ok{{/if_not_equals}}", &vars(&[("A", "y")])),
            "ok"
        );
    }

    #[test]
    fn whitespace_control_and_block_comments() {
        let v = vars(&[("A", "x")]);
        assert_eq!(render_plain("hello   {{~A~}}   world", &v), "helloxworld");
        assert_eq!(render_plain("a{{!-- hidden {{Tag}} --}}b", &v), "ab");
    }

    #[test]
    fn json_mode_keeps_valid_json_without_double_escaping() {
        let v = vars(&[
            ("Overview", "He said \"hello\"\nLine 2"),
            ("Name", "Tom & Jerry"),
        ]);
        let t = r#"{"desc": "> {{{Overview}}}", "name": "{{Name}}", "enc": "{{json_encode Name}}"}"#;
        let out = render_json(t, &v);
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid json");
        assert_eq!(parsed["desc"], "> He said \"hello\"\nLine 2");
        assert_eq!(parsed["name"], "Tom & Jerry");
        assert_eq!(parsed["enc"], "Tom & Jerry");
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
        assert_eq!(
            render("{{link_to (url_encode Name) \"t\"}}", &vars(&[("Name", "a b")])),
            "<a href=\"a%20b\">t</a>"
        );
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(ticks_to_hms(36_000_000_000), "01:00:00");
    }
}
