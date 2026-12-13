//! Bounded command lists. Parse before dispatch, expand only executed commands.
use crate::{Monitor, Res};
use alloc::{string::String, vec::Vec};
pub fn expand(env: &crate::env::Env, s: &str) -> Result<String, &'static str> {
    let mut rest = s;
    let mut result = String::new();
    let mut quote = None;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if matches!(c, '\'' | '"') {
            if quote == Some(c) {
                quote = None
            } else if quote.is_none() {
                quote = Some(c)
            }
        }
        if c == '$' && quote != Some('\'') {
            let key = if let Some(t) = rest.strip_prefix('{') {
                let (key, end) = t.split_once('}').ok_or("unterminated variable")?;
                rest = end;
                key
            } else {
                let n = rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                if n == 0 {
                    result.push(c);
                    continue;
                }
                let (key, end) = rest.split_at(n);
                rest = end;
                key
            };
            let value = env.get(key);
            if value.is_empty()
                && key != "bootargs"
                && !s.starts_with("test ")
                && !s.starts_with("[ ")
            {
                return Err("unknown variable");
            }
            result.push_str(value)
        } else {
            result.push(c)
        }
        if result.len() > 2047 {
            return Err("expanded line too long");
        }
    }
    Ok(result)
}

type List<'a> = Vec<(&'a str, Node<'a>)>;
enum Node<'a> {
    Cmd(&'a str),
    If(List<'a>, List<'a>, List<'a>),
    For(&'a str, &'a str, List<'a>),
    While(bool, List<'a>, List<'a>),
}
fn tokens(s: &str) -> Result<Vec<&str>, &'static str> {
    let mut v = Vec::new();
    let mut start = 0;
    let mut q = None;
    let mut comment = false;
    let mut iter = s.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if comment {
            start = i + 1;
            if c == '\n' {
                comment = false;
                v.push(";")
            }
            continue;
        }
        if let Some(end) = q {
            if c == end {
                q = None
            }
            continue;
        }
        if c == '\'' || c == '"' {
            q = Some(c);
            continue;
        }
        if c == '#' && s[start..i].trim().is_empty() {
            comment = true;
            continue;
        }
        if c.is_whitespace() || matches!(c, ';' | '&' | '|') {
            if start < i {
                v.push(&s[start..i])
            }
            start = i + 1;
            match c {
                ';' | '\n' => v.push(";"),
                '&' | '|' => {
                    if iter.next().map(|it| it.1) != Some(c) {
                        return Err("hush operator");
                    }
                    start += 1;
                    v.push(&s[i..start])
                }
                _ => {}
            }
        }
        if v.len() > 4096 {
            return Err("script tokens");
        }
    }
    if q.is_some() {
        return Err("unclosed quote");
    }
    if start < s.len() && !comment {
        v.push(&s[start..])
    }
    Ok(v)
}
struct Parser<'a> {
    s: &'a str,
    t: Vec<&'a str>,
    i: usize,
}
impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.t.get(self.i).copied().unwrap_or("")
    }
    fn take(&mut self, k: &str) -> bool {
        if self.peek() == k {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, k: &str) -> Res {
        if self.take(k) {
            Ok(())
        } else {
            Err("hush syntax")
        }
    }
    fn phrase(&mut self) -> Result<&'a str, &'static str> {
        let first = self.i;
        while !matches!(self.peek(), "" | ";" | "&&" | "||") {
            self.i += 1
        }
        if first == self.i {
            return Err("expected command");
        }
        let offset = |x: &str| x.as_ptr() as usize - self.s.as_ptr() as usize;
        let last = self.t[self.i - 1];
        Ok(&self.s[offset(self.t[first])..offset(last) + last.len()])
    }
    fn branch(&mut self, d: usize) -> Result<Node<'a>, &'static str> {
        let cond = self.list(d)?;
        self.need("then")?;
        let yes = self.list(d)?;
        let no = if self.take("elif") {
            alloc::vec![(";", self.branch(d + 1)?)]
        } else if self.take("else") {
            self.list(d)?
        } else {
            Vec::new()
        };
        Ok(Node::If(cond, yes, no))
    }
    fn list(&mut self, d: usize) -> Result<List<'a>, &'static str> {
        if d > 12 {
            return Err("hush nesting");
        }
        let mut out = Vec::new();
        let mut op = ";";
        loop {
            while self.take(";") {}
            let key = self.peek();
            if matches!(key, "" | "then" | "else" | "elif" | "fi" | "do" | "done") {
                if op != ";" || d > 0 && out.is_empty() {
                    return Err("hush syntax");
                }
                return Ok(out);
            }
            let node = if self.take("if") {
                let n = self.branch(d + 1)?;
                self.need("fi")?;
                n
            } else if self.take("for") {
                let name = self.peek();
                self.i += 1;
                self.need("in")?;
                let items = self.phrase()?;
                self.need(";")?;
                while self.take(";") {}
                self.need("do")?;
                let body = self.list(d + 1)?;
                self.need("done")?;
                Node::For(name, items, body)
            } else if self.take("while") || self.take("until") {
                let c = self.list(d + 1)?;
                self.need("do")?;
                let b = self.list(d + 1)?;
                self.need("done")?;
                Node::While(key == "while", c, b)
            } else {
                Node::Cmd(self.phrase()?)
            };
            out.push((op, node));
            op = match self.peek() {
                x @ ("&&" | "||") => {
                    self.i += 1;
                    x
                }
                "" | ";" => ";",
                _ => return Err("expected separator"),
            };
        }
    }
}
impl Monitor {
    pub(super) fn hush(&mut self, s: &str, depth: usize, budget: &mut usize) -> Res {
        // Keep single commands allocation-free, including heap diagnostics.
        if !s.contains([';', '&', '|', '\n', '\r', '\'', '"', '#'])
            && !matches!(
                s.split_ascii_whitespace().next(),
                Some(
                    "if" | "for"
                        | "while"
                        | "until"
                        | "then"
                        | "else"
                        | "elif"
                        | "fi"
                        | "do"
                        | "done"
                        | "!"
                )
            )
        {
            return self.run(s.trim(), depth, budget);
        }
        let mut p = Parser {
            s,
            t: tokens(s)?,
            i: 0,
        };
        let nodes = p.list(0)?;
        if !p.peek().is_empty() {
            return Err("unexpected keyword");
        }
        self.eval(&nodes, depth, budget)
    }
    fn eval(&mut self, list: &List, depth: usize, budget: &mut usize) -> Res {
        let mut last = Ok(());
        for (op, n) in list {
            if *op == ";" {
                last?
            }
            if *op == "&&" && last.is_err() || *op == "||" && last.is_ok() {
                continue;
            }
            last = match n {
                Node::Cmd(cmd) => {
                    if let Some(rest) = cmd.strip_prefix("! ") {
                        if self.run(rest.trim(), depth, budget).is_ok() {
                            Err("false")
                        } else {
                            Ok(())
                        }
                    } else {
                        self.run(cmd, depth, budget)
                    }
                }
                Node::If(c, y, n) => {
                    let cond = self.eval(c, depth, budget);
                    if *budget == 0 {
                        return Err("script command limit");
                    }
                    self.eval(if cond.is_ok() { y } else { n }, depth, budget)
                }
                Node::For(name, items, b) => {
                    for val in expand(&self.env, items)?.split_ascii_whitespace() {
                        self.env.set(name, val)?;
                        self.eval(b, depth, budget)?
                    }
                    Ok(())
                }
                Node::While(expected, c, b) => {
                    loop {
                        let ok = self.eval(c, depth, budget).is_ok();
                        if *budget == 0 {
                            return Err("script command limit");
                        }
                        if ok != *expected {
                            break;
                        }
                        self.eval(b, depth, budget)?
                    }
                    Ok(())
                }
            };
            if *budget == 0 && last.is_err() {
                return Err("script command limit");
            }
        }
        last
    }
}
pub fn test(op: &str, args: core::str::SplitAsciiWhitespace) -> Res {
    let mut a: Vec<_> = args.collect();
    if op == "[" && a.pop() != Some("]") {
        return Err("expected ]");
    }
    let num = |x: &str| x.parse::<i64>().map_err(|_| "test integer");
    let unquote = |x: &&str| x.trim_matches(['"', '\'']).is_empty();
    let result = match a.as_slice() {
        [x] => !unquote(x),
        ["-n", x] => !unquote(x),
        ["-z", x] => unquote(x),
        [x, "=" | "==", y] => x.trim_matches(['"', '\'']) == y.trim_matches(['"', '\'']),
        [x, "!=", y] => x.trim_matches(['"', '\'']) != y.trim_matches(['"', '\'']),
        [x, k, y] => {
            let (x, y) = (num(x)?, num(y)?);
            match *k {
                "-eq" => x == y,
                "-ne" => x != y,
                "-lt" => x < y,
                "-gt" => x > y,
                "-le" => x <= y,
                "-ge" => x >= y,
                _ => return Err("test operator"),
            }
        }
        _ => return Err("test syntax"),
    };
    if result {
        Ok(())
    } else {
        Err("false")
    }
}
