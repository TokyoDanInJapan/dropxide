//! Tokeniser and C preprocessor for shader text.

use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Id(Rc<str>),
    Float(f64),
    Int(i64),
    Sym(&'static str),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    /// Macros this token came from, which must not expand again.
    from: Option<Rc<Origin>>,
}

#[derive(Debug)]
struct Origin(Rc<str>, Option<Rc<Origin>>);

impl Token {
    fn came_from(&self, name: &str) -> bool {
        let mut o = self.from.as_ref();
        while let Some(n) = o {
            if &*n.0 == name {
                return true;
            }
            o = n.1.as_ref();
        }
        false
    }
    fn is(&self, s: &str) -> bool {
        matches!(self.tok, Tok::Sym(t) if t == s)
    }
}

/// Longest first, so that the first match is the right one.
const SYMBOLS: [&str; 46] = [
    "<<=", ">>=", "##", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "==", "!=",
    "<=", ">=", "&&", "||", "<<", ">>", "+", "-", "*", "/", "%", "=", "<", ">", "!", "?", ":", ";",
    ",", ".", "(", ")", "[", "]", "{", "}", "&", "|", "^", "~", "#",
];

/// Enough for any real preset, and a stop for macros that expand without end.
const MAX_TOKENS: usize = 200_000;

pub fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let starts = |s: &str, i: usize| matches!(s.as_bytes().get(i + 1), Some(b'/' | b'*'));
    while let Some((i, _)) = rest.match_indices('/').find(|(i, _)| starts(rest, *i)) {
        out.push_str(&rest[..i]);
        let comment = &rest[i..];
        let len = if comment.starts_with("//") {
            comment.find('\n').unwrap_or(comment.len())
        } else {
            comment[2..].find("*/").map_or(comment.len(), |n| n + 4)
        };
        // keep line numbers right, and keep the words either side apart
        out.push(' ');
        out.extend(comment[..len].matches('\n'));
        rest = &comment[len..];
    }
    out + rest
}

fn number(s: &str) -> Option<(Tok, usize)> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    if s.starts_with("0x") || s.starts_with("0X") {
        let end = 2 + s[2..].bytes().take_while(u8::is_ascii_hexdigit).count();
        return Some((Tok::Int(i64::from_str_radix(&s[2..end], 16).ok()?), end));
    }
    let whole = digits(0);
    let mut end = whole;
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
        if end == 1 {
            return None; // a lone dot
        }
    } else if whole == 0 {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = matches!(b.get(end + 1), Some(b'+' | b'-')) as usize;
        let exp = digits(end + 1 + sign);
        if exp > end + 1 + sign {
            end = exp;
        }
    }
    let value: f64 = s[..end].parse().ok()?;
    let mut float = end > whole;
    let mut next = end;
    while let Some(c) = b.get(next).map(u8::to_ascii_lowercase) {
        match c {
            b'f' | b'h' => float = true,
            b'l' | b'u' => {}
            _ => break,
        }
        next += 1;
    }
    let tok = if float {
        Tok::Float(value)
    } else {
        Tok::Int(value as i64)
    };
    Some((tok, next))
}

fn tokenise(text: &str, line: u32, out: &mut Vec<Token>) -> Result<(), String> {
    let mut s = text.trim_start();
    while let Some(c) = s.chars().next() {
        let (tok, len) = if c.is_ascii_alphabetic() || c == '_' {
            let end = s
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(s.len());
            (Tok::Id(s[..end].into()), end)
        } else if let Some(n) = number(s) {
            n
        } else if let Some(sym) = SYMBOLS.iter().find(|t| s.starts_with(**t)) {
            (Tok::Sym(sym), sym.len())
        } else {
            return Err(format!("line {line}: unexpected character {c:?}"));
        };
        out.push(Token {
            tok,
            line,
            from: None,
        });
        s = s[len..].trim_start();
    }
    Ok(())
}

struct Macro {
    params: Option<Vec<Rc<str>>>,
    body: Vec<Token>,
}

#[derive(Default)]
pub struct Preprocessor {
    macros: HashMap<Rc<str>, Macro>,
    /// Tokens handled so far, for [`MAX_TOKENS`].
    work: usize,
}

impl Preprocessor {
    /// Tokenise text, running its directives and expanding its macros.
    pub fn run(&mut self, text: &str) -> Result<Vec<Token>, String> {
        let text = text.replace('\r', "\n");
        let mut out = Vec::new();
        let mut pending = Vec::new();
        // for each open #if: is this part active, has any part been active
        let mut ifs: Vec<(bool, bool)> = Vec::new();
        let mut lines = text.split('\n').zip(1..);
        while let Some((l, no)) = lines.next() {
            let mut l = l.to_owned();
            while l.trim_end().ends_with('\\') {
                l.truncate(l.trim_end().len() - 1);
                match lines.next() {
                    Some((more, _)) => l.push_str(more),
                    None => break,
                }
            }
            let active = ifs.iter().all(|i| i.0);
            let Some(directive) = l.trim_start().strip_prefix('#') else {
                if active {
                    tokenise(&l, no, &mut pending)?;
                }
                continue;
            };
            let directive = directive.trim();
            let end = directive
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(directive.len());
            let (name, arg) = directive.split_at(end);
            if active {
                self.expand(std::mem::take(&mut pending), &mut out)?;
            }
            let outer = |ifs: &[(bool, bool)]| ifs[..ifs.len() - 1].iter().all(|i| i.0);
            let open = || format!("line {no}: #{name} without #if");
            match name {
                "if" | "ifdef" | "ifndef" => {
                    let on = active
                        && match name {
                            "if" => self.condition(arg, no)?,
                            _ => self.macros.contains_key(arg.trim()) == (name == "ifdef"),
                        };
                    ifs.push((on, on));
                }
                "elif" => {
                    let (_, done) = *ifs.last().ok_or_else(open)?;
                    let on = !done && outer(&ifs) && self.condition(arg, no)?;
                    *ifs.last_mut().unwrap() = (on, done || on);
                }
                "else" => {
                    let last = ifs.last_mut().ok_or_else(open)?;
                    *last = (!last.1, true);
                }
                "endif" => {
                    ifs.pop().ok_or_else(open)?;
                }
                "define" if active => self.define(arg, no)?,
                "undef" if active => {
                    self.macros.remove(arg.trim());
                }
                "error" if active => return Err(format!("line {no}: {arg}")),
                _ => {}
            }
        }
        self.expand(pending, &mut out)?;
        Ok(out)
    }

    fn define(&mut self, arg: &str, line: u32) -> Result<(), String> {
        let arg = arg.trim_start();
        let end = arg
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(arg.len());
        let (name, mut rest) = arg.split_at(end);
        if name.is_empty() {
            return Err(format!("line {line}: #define needs a name"));
        }
        // parameters only if the bracket touches the name
        let params = match rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
            Some((params, body)) => {
                rest = body;
                let names = params.split(',').map(|p| p.trim().into());
                Some(names.filter(|p: &Rc<str>| !p.is_empty()).collect())
            }
            None => None,
        };
        let mut body = Vec::new();
        tokenise(rest, line, &mut body)?;
        self.macros.insert(name.into(), Macro { params, body });
        Ok(())
    }

    fn expand(&mut self, input: Vec<Token>, out: &mut Vec<Token>) -> Result<(), String> {
        let mut work = self.work;
        let result = self.expand_within(input, out, &mut work, 0);
        self.work = work;
        result
    }

    fn expand_within(
        &self,
        input: Vec<Token>,
        out: &mut Vec<Token>,
        work: &mut usize,
        depth: u32,
    ) -> Result<(), String> {
        let mut stack: Vec<Token> = input.into_iter().rev().collect();
        while let Some(t) = stack.pop() {
            *work += 1;
            if *work + stack.len() > MAX_TOKENS || depth > 32 {
                return Err(format!("line {}: macros expand to too much", t.line));
            }
            let name = match &t.tok {
                Tok::Id(name) if !t.came_from(name) => name.clone(),
                _ => {
                    out.push(t);
                    continue;
                }
            };
            let Some(m) = self.macros.get(&name) else {
                out.push(t);
                continue;
            };
            let mut args: Vec<Vec<Token>> = Vec::new();
            if let Some(params) = &m.params {
                if !stack.last().is_some_and(|n| n.is("(")) {
                    out.push(t);
                    continue;
                }
                stack.pop();
                let mut nesting = 0;
                let mut arg = Vec::new();
                loop {
                    let Some(n) = stack.pop() else {
                        return Err(format!("line {}: {name}( is never closed", t.line));
                    };
                    if nesting == 0 && (n.is(")") || n.is(",")) {
                        let mut expanded = Vec::new();
                        let done = n.is(")");
                        self.expand_within(
                            std::mem::take(&mut arg),
                            &mut expanded,
                            work,
                            depth + 1,
                        )?;
                        args.push(expanded);
                        if done {
                            break;
                        }
                        continue;
                    }
                    nesting += (n.is("(") as i32) - (n.is(")") as i32);
                    arg.push(n);
                }
                if args.len() != params.len().max(1) {
                    return Err(format!(
                        "line {}: {name} takes {} arguments, not {}",
                        t.line,
                        params.len(),
                        args.len()
                    ));
                }
            }
            let from = Some(Rc::new(Origin(name, t.from.clone())));
            let start = stack.len();
            let mut paste = false;
            for b in &m.body {
                if b.is("##") {
                    paste = true;
                    continue;
                }
                let param = match (&b.tok, &m.params) {
                    (Tok::Id(id), Some(params)) => params.iter().position(|p| p == id),
                    _ => None,
                };
                let first = stack.len();
                match param {
                    Some(i) => stack.extend(args[i].iter().cloned()),
                    None => stack.push(Token {
                        from: from.clone(),
                        line: t.line,
                        ..b.clone()
                    }),
                }
                if std::mem::take(&mut paste) && first > start && stack.len() > first {
                    let right = stack.remove(first);
                    if let (Tok::Id(l), r) = (&stack[first - 1].tok, &right.tok) {
                        let joined = match r {
                            Tok::Id(r) => format!("{l}{r}"),
                            Tok::Int(r) => format!("{l}{r}"),
                            _ => return Err(format!("line {}: cannot join with ##", t.line)),
                        };
                        stack[first - 1].tok = Tok::Id(joined.into());
                    }
                }
                if stack.len() > MAX_TOKENS {
                    return Err(format!("line {}: macros expand to too much", t.line));
                }
            }
            stack[start..].reverse();
        }
        Ok(())
    }

    fn condition(&mut self, text: &str, line: u32) -> Result<bool, String> {
        let mut raw = Vec::new();
        tokenise(text, line, &mut raw)?;
        // settle defined(X) before macros expand
        let mut tokens = Vec::new();
        let mut it = raw.into_iter().peekable();
        while let Some(mut t) = it.next() {
            if t.tok == Tok::Id("defined".into()) {
                let bracket = it.next_if(|n| n.is("(")).is_some();
                let known = match it.next().map(|n| n.tok) {
                    Some(Tok::Id(n)) => self.macros.contains_key(&n),
                    _ => return Err(format!("line {line}: defined needs a name")),
                };
                if bracket {
                    it.next_if(|n| n.is(")"));
                }
                t.tok = Tok::Int(known as i64);
            }
            tokens.push(t);
        }
        let mut out = Vec::new();
        self.expand(tokens, &mut out)?;
        out.reverse();
        let v = condition_value(&mut out, 0, 0)
            .ok_or_else(|| format!("line {line}: cannot work out this #if"))?;
        Ok(v != 0.0)
    }
}

/// How tightly a binary operator binds. Assignment is handled elsewhere.
pub fn precedence(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | ">" | "<=" | ">=" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => return None,
    })
}

fn condition_value(t: &mut Vec<Token>, min: u8, depth: u32) -> Option<f64> {
    if depth > 64 {
        return None;
    }
    let mut left = match t.pop()?.tok {
        Tok::Int(i) => i as f64,
        Tok::Float(f) => f,
        Tok::Id(_) => 0.0,
        Tok::Sym("!") => (condition_value(t, 11, depth + 1)? == 0.0) as u8 as f64,
        Tok::Sym("-") => -condition_value(t, 11, depth + 1)?,
        Tok::Sym("(") => {
            let v = condition_value(t, 0, depth + 1)?;
            t.pop().filter(|n| n.is(")"))?;
            v
        }
        _ => return None,
    };
    while let Some(Tok::Sym(op)) = t.last().map(|n| n.tok.clone()) {
        let Some(p) = precedence(op).filter(|p| *p > min) else {
            break;
        };
        t.pop();
        let right = condition_value(t, p, depth + 1)?;
        let b = |v: bool| v as u8 as f64;
        left = match op {
            "||" => b(left != 0.0 || right != 0.0),
            "&&" => b(left != 0.0 && right != 0.0),
            "==" => b(left == right),
            "!=" => b(left != right),
            "<" => b(left < right),
            ">" => b(left > right),
            "<=" => b(left <= right),
            ">=" => b(left >= right),
            "+" => left + right,
            "-" => left - right,
            "*" => left * right,
            "/" => left / right,
            "%" => left % right,
            _ => return None,
        };
    }
    Some(left)
}
