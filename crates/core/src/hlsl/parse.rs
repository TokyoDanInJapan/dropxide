//! Parser for the HLSL that Direct3D 9 accepted.

use super::lex::{precedence, Tok, Token};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Base {
    Bool,
    Int,
    Float,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Void,
    Sampler,
    /// A scalar (size 1) or a vector.
    Vec(Base, u8),
    /// Rows, then columns, as HLSL writes them.
    Mat(u8, u8),
    Array(Box<Ty>, u32),
}

pub const FLOAT: Ty = Ty::Vec(Base::Float, 1);

#[derive(Clone, Debug)]
pub enum Expr {
    Float(f64),
    Int(i64),
    Bool(bool),
    Var(Rc<str>),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Cond(Box<[Expr; 3]>),
    /// The operator is empty for a plain `=`.
    Assign(&'static str, Box<Expr>, Box<Expr>),
    /// `++` or `--`, and whether it comes before its operand.
    Step(&'static str, bool, Box<Expr>),
    Call(Rc<str>, Vec<Expr>),
    /// A constructor such as `float3(...)`.
    Make(Ty, Vec<Expr>),
    Cast(Ty, Box<Expr>),
    Member(Box<Expr>, Rc<str>),
    Index(Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    /// `{a, b, c}`
    List(Vec<Expr>),
}

#[derive(Clone, Debug)]
pub struct Var {
    pub ty: Ty,
    pub name: Rc<str>,
    pub init: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub line: u32,
    pub kind: StmtKind,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Declare(Vec<Var>),
    Expr(Expr),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    Loop {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
        /// `do … while`: test after the body, not before.
        test_last: bool,
    },
    Block(Vec<Stmt>),
    Return(Option<Expr>),
    Break,
    Continue,
    Discard,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub ty: Ty,
    pub name: Rc<str>,
    pub input: bool,
    pub output: bool,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub line: u32,
    pub ret: Ty,
    pub name: Rc<str>,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
}

#[derive(Default, Debug)]
pub struct Module {
    pub functions: Vec<Function>,
    pub globals: Vec<(u32, Var)>,
}

type Result<T> = std::result::Result<T, String>;

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: u32,
    /// How deep the expression just parsed is because of chains in it, such as
    /// `1 + 1 + 1`.
    links: u32,
}

/// Chains become trees as deep as they are long, and later steps walk trees by
/// recursion. Browsers give that much less room than other programs get.
const MAX_LINKS: u32 = 2_000;
const MAX_DIMENSIONS: usize = 8;

const MODIFIERS: [&str; 12] = [
    "static",
    "const",
    "uniform",
    "extern",
    "volatile",
    "shared",
    "precise",
    "inline",
    "varying",
    "nointerpolation",
    "row_major",
    "column_major",
];

fn type_name(name: &str) -> Option<Ty> {
    let (base, dims) = [
        ("float", Base::Float),
        ("half", Base::Float),
        ("double", Base::Float),
        ("fixed", Base::Float),
        ("int", Base::Int),
        ("uint", Base::Int),
        ("bool", Base::Bool),
    ]
    .iter()
    .find_map(|(n, b)| Some((*b, name.strip_prefix(n)?.as_bytes())))?;
    let n = |c: u8| (b'1'..=b'4').contains(&c).then(|| c - b'0');
    Some(match dims {
        [] => Ty::Vec(base, 1),
        [c] => Ty::Vec(base, n(*c)?),
        [r, b'x', c] => match (n(*r)?, n(*c)?) {
            (1, k) | (k, 1) => Ty::Vec(base, k),
            (r, c) => Ty::Mat(r, c),
        },
        _ => return None,
    })
}

fn is_sampler(name: &str) -> bool {
    ["sampler", "texture"].iter().any(|p| {
        name.strip_prefix(p)
            .is_some_and(|r| matches!(r, "" | "1D" | "2D" | "3D" | "CUBE" | "_state"))
    })
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
            links: 0,
        }
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos).map(|t| &t.tok)
    }
    fn line(&self) -> u32 {
        let last = self.tokens.len().saturating_sub(1);
        self.tokens.get(self.pos.min(last)).map_or(0, |t| t.line)
    }
    fn err<T>(&self, what: &str) -> Result<T> {
        let found = match self.peek() {
            Some(Tok::Id(s)) => format!("{s:?}"),
            Some(Tok::Sym(s)) => format!("{s:?}"),
            Some(Tok::Int(n)) => n.to_string(),
            Some(Tok::Float(n)) => n.to_string(),
            None => "the end".into(),
        };
        Err(format!(
            "line {}: expected {what}, found {found}",
            self.line()
        ))
    }
    fn at(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(t)) if *t == s)
    }
    fn eat(&mut self, s: &str) -> bool {
        let yes = self.at(s);
        self.pos += yes as usize;
        yes
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            self.err(&format!("{s:?}"))
        }
    }
    fn at_word(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Id(t)) if &**t == s)
    }
    fn eat_word(&mut self, s: &str) -> bool {
        let yes = self.at_word(s);
        self.pos += yes as usize;
        yes
    }
    fn ident(&mut self) -> Result<Rc<str>> {
        match self.peek() {
            Some(Tok::Id(s)) => {
                let s = s.clone();
                self.pos += 1;
                Ok(s)
            }
            _ => self.err("a name"),
        }
    }
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= 80 {
            return Err(format!("line {}: nested too deeply", self.line()));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// Parse something that sits beside what came before it, not on top of it.
    fn beside<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let before = std::mem::take(&mut self.links);
        let r = f(self)?;
        self.links = self.links.max(before);
        Ok(r)
    }
    /// Add one more link to a chain.
    fn link(&mut self) -> Result<()> {
        self.links += 1;
        if self.links > MAX_LINKS {
            return Err(format!("line {}: the expression is too long", self.line()));
        }
        Ok(())
    }

    fn at_type(&self) -> bool {
        match self.peek() {
            Some(Tok::Id(n)) => {
                MODIFIERS.contains(&&**n) || type_name(n).is_some() || is_sampler(n)
            }
            _ => false,
        }
    }
    fn ty(&mut self) -> Result<Ty> {
        while MODIFIERS.iter().any(|m| self.at_word(m)) {
            self.pos += 1;
        }
        let ty = match self.peek() {
            Some(Tok::Id(n)) if &**n == "void" => Ty::Void,
            Some(Tok::Id(n)) if is_sampler(n) => Ty::Sampler,
            Some(Tok::Id(n)) => match type_name(n) {
                Some(t) => t,
                None => return self.err("a type"),
            },
            _ => return self.err("a type"),
        };
        self.pos += 1;
        Ok(ty)
    }

    /// Skip `: SEMANTIC` or `: register(c0)`.
    fn skip_semantic(&mut self) -> Result<()> {
        while self.eat(":") {
            self.ident()?;
            if self.eat("(") {
                while !self.eat(")") {
                    if self.peek().is_none() {
                        return self.err("\")\"");
                    }
                    self.pos += 1;
                }
            }
        }
        Ok(())
    }
    fn skip_braces(&mut self) -> Result<()> {
        self.expect("{")?;
        let mut open = 1;
        while open > 0 {
            match self.peek() {
                Some(Tok::Sym("{")) => open += 1,
                Some(Tok::Sym("}")) => open -= 1,
                None => return self.err("\"}\""),
                _ => {}
            }
            self.pos += 1;
        }
        Ok(())
    }

    /// The variables of a declaration, after its type, up to the semicolon.
    fn declarators(&mut self, ty: Ty, mut name: Rc<str>) -> Result<Vec<Var>> {
        let mut vars = Vec::new();
        loop {
            let mut sizes = Vec::new();
            while self.eat("[") {
                match self.peek() {
                    Some(Tok::Int(n)) if (1..=1024).contains(n) => sizes.push(*n as u32),
                    _ => return self.err("an array size from 1 to 1024"),
                }
                self.pos += 1;
                self.expect("]")?;
                if sizes.len() > MAX_DIMENSIONS {
                    return self.err("fewer dimensions");
                }
            }
            self.skip_semantic()?;
            let init = if !self.eat("=") {
                None
            } else if ty == Ty::Sampler {
                self.eat_word("sampler_state");
                self.skip_braces()?;
                None
            } else {
                Some(self.assignment()?)
            };
            let ty = sizes
                .iter()
                .rev()
                .fold(ty.clone(), |t, n| Ty::Array(Box::new(t), *n));
            vars.push(Var { ty, name, init });
            if !self.eat(",") {
                break;
            }
            name = self.ident()?;
        }
        self.expect(";")?;
        Ok(vars)
    }

    /// Global declarations and functions, to the end.
    pub fn module(&mut self) -> Result<Module> {
        let mut m = Module::default();
        while self.peek().is_some() {
            if self.eat(";") {
                continue;
            }
            let line = self.line();
            let ty = self.ty()?;
            let name = self.ident()?;
            if !self.eat("(") {
                m.globals
                    .extend(self.declarators(ty, name)?.into_iter().map(|v| (line, v)));
                continue;
            }
            let mut params = Vec::new();
            while !self.eat(")") {
                if !params.is_empty() {
                    self.expect(",")?;
                }
                if self.eat_word("void") {
                    continue;
                }
                let (mut input, mut output) = (true, false);
                loop {
                    if self.eat_word("inout") {
                        output = true;
                    } else if self.eat_word("out") {
                        (input, output) = (false, true);
                    } else if !self.eat_word("in") {
                        break;
                    }
                }
                let ty = self.ty()?;
                let name = self.ident()?;
                self.skip_semantic()?;
                params.push(Param {
                    ty,
                    name,
                    input,
                    output,
                });
            }
            self.skip_semantic()?;
            if self.eat(";") {
                continue; // a prototype
            }
            let body = self.block()?;
            m.functions.push(Function {
                line,
                ret: ty,
                name,
                params,
                body,
            });
        }
        Ok(m)
    }

    fn block(&mut self) -> Result<Vec<Stmt>> {
        self.expect("{")?;
        let mut v = Vec::new();
        while !self.eat("}") {
            v.push(self.statement()?);
        }
        Ok(v)
    }

    fn statement(&mut self) -> Result<Stmt> {
        self.nested(|p| {
            // attributes such as [unroll]
            while p.at("[") {
                while !p.eat("]") {
                    if p.peek().is_none() {
                        return p.err("\"]\"");
                    }
                    p.pos += 1;
                }
            }
            let line = p.line();
            Ok(Stmt {
                line,
                kind: p.statement_kind()?,
            })
        })
    }

    fn bracketed(&mut self) -> Result<Expr> {
        self.expect("(")?;
        let e = self.expr()?;
        self.expect(")")?;
        Ok(e)
    }

    fn statement_kind(&mut self) -> Result<StmtKind> {
        if self.at("{") {
            return Ok(StmtKind::Block(self.block()?));
        }
        if self.eat(";") {
            return Ok(StmtKind::Block(Vec::new()));
        }
        if self.at_type()
            && !matches!(self.tokens.get(self.pos + 1), Some(t) if t.tok == Tok::Sym("("))
        {
            let ty = self.ty()?;
            let name = self.ident()?;
            return Ok(StmtKind::Declare(self.declarators(ty, name)?));
        }
        if self.eat_word("if") {
            let cond = self.bracketed()?;
            let then = Box::new(self.statement()?);
            let other = if self.eat_word("else") {
                Some(Box::new(self.statement()?))
            } else {
                None
            };
            return Ok(StmtKind::If(cond, then, other));
        }
        if self.eat_word("while") {
            let cond = Some(self.bracketed()?);
            let body = Box::new(self.statement()?);
            return Ok(StmtKind::Loop {
                init: None,
                cond,
                step: None,
                body,
                test_last: false,
            });
        }
        if self.eat_word("do") {
            let body = Box::new(self.statement()?);
            if !self.eat_word("while") {
                return self.err("\"while\"");
            }
            let cond = Some(self.bracketed()?);
            self.expect(";")?;
            return Ok(StmtKind::Loop {
                init: None,
                cond,
                step: None,
                body,
                test_last: true,
            });
        }
        if self.eat_word("for") {
            self.expect("(")?;
            let init = Some(Box::new(self.statement()?));
            let cond = if self.at(";") {
                None
            } else {
                Some(self.expr()?)
            };
            self.expect(";")?;
            let step = if self.at(")") {
                None
            } else {
                Some(self.expr()?)
            };
            self.expect(")")?;
            let body = Box::new(self.statement()?);
            return Ok(StmtKind::Loop {
                init,
                cond,
                step,
                body,
                test_last: false,
            });
        }
        let kind = if self.eat_word("return") {
            StmtKind::Return(if self.at(";") {
                None
            } else {
                Some(self.expr()?)
            })
        } else if self.eat_word("break") {
            StmtKind::Break
        } else if self.eat_word("continue") {
            StmtKind::Continue
        } else if self.eat_word("discard") {
            StmtKind::Discard
        } else {
            StmtKind::Expr(self.expr()?)
        };
        self.expect(";")?;
        Ok(kind)
    }

    fn expr(&mut self) -> Result<Expr> {
        let mut e = self.assignment()?;
        while self.eat(",") {
            e = Expr::Comma(Box::new(e), Box::new(self.beside(Self::assignment)?));
            self.link()?;
        }
        Ok(e)
    }

    fn assignment(&mut self) -> Result<Expr> {
        self.nested(|p| {
            if p.eat("{") {
                let mut items = Vec::new();
                p.links = 0;
                while !p.eat("}") {
                    items.push(p.beside(Self::assignment)?);
                    if !p.eat(",") {
                        p.expect("}")?;
                        break;
                    }
                }
                return Ok(Expr::List(items));
            }
            let left = p.binary(0)?;
            if p.eat("?") {
                let a = p.beside(Self::assignment)?;
                p.expect(":")?;
                let b = p.beside(Self::assignment)?;
                return Ok(Expr::Cond(Box::new([left, a, b])));
            }
            let op = match p.peek() {
                Some(Tok::Sym(s)) => match *s {
                    "=" => "",
                    "+=" => "+",
                    "-=" => "-",
                    "*=" => "*",
                    "/=" => "/",
                    "%=" => "%",
                    "&=" => "&",
                    "|=" => "|",
                    "^=" => "^",
                    "<<=" => "<<",
                    ">>=" => ">>",
                    _ => return Ok(left),
                },
                _ => return Ok(left),
            };
            p.pos += 1;
            let right = p.beside(Self::assignment)?;
            Ok(Expr::Assign(op, Box::new(left), Box::new(right)))
        })
    }

    fn binary(&mut self, min: u8) -> Result<Expr> {
        let mut left = self.unary()?;
        while let Some(Tok::Sym(op)) = self.peek() {
            let op = *op;
            let Some(p) = precedence(op).filter(|p| *p > min) else {
                break;
            };
            self.pos += 1;
            let right = self.beside(|s| s.binary(p))?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
            self.link()?;
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr> {
        self.nested(|p| {
            for op in ["++", "--"] {
                if p.eat(op) {
                    return Ok(Expr::Step(op, true, Box::new(p.unary()?)));
                }
            }
            for op in ["-", "!", "~"] {
                if p.eat(op) {
                    return Ok(Expr::Unary(op, Box::new(p.unary()?)));
                }
            }
            if p.eat("+") {
                return p.unary();
            }
            let cast = match (p.tokens.get(p.pos + 1), p.tokens.get(p.pos + 2)) {
                (
                    Some(Token {
                        tok: Tok::Id(n), ..
                    }),
                    Some(Token {
                        tok: Tok::Sym(")"), ..
                    }),
                ) if p.at("(") => type_name(n),
                _ => None,
            };
            if let Some(ty) = cast {
                p.pos += 3;
                return Ok(Expr::Cast(ty, Box::new(p.unary()?)));
            }
            p.postfix()
        })
    }

    fn args(&mut self) -> Result<Vec<Expr>> {
        self.expect("(")?;
        let mut v = Vec::new();
        self.links = 0;
        while !self.eat(")") {
            if !v.is_empty() {
                self.expect(",")?;
            }
            v.push(self.beside(Self::assignment)?);
        }
        Ok(v)
    }

    fn postfix(&mut self) -> Result<Expr> {
        self.links = 0;
        let mut e = match self.peek().cloned() {
            Some(Tok::Int(n)) => {
                self.pos += 1;
                Expr::Int(n)
            }
            Some(Tok::Float(n)) => {
                self.pos += 1;
                Expr::Float(n)
            }
            Some(Tok::Sym("(")) => self.bracketed()?,
            Some(Tok::Id(name)) => {
                self.pos += 1;
                match (&*name, type_name(&name)) {
                    ("true", _) => Expr::Bool(true),
                    ("false", _) => Expr::Bool(false),
                    (_, Some(ty)) => Expr::Make(ty, self.args()?),
                    _ if self.at("(") => Expr::Call(name, self.args()?),
                    _ => Expr::Var(name),
                }
            }
            _ => return self.err("a value"),
        };
        loop {
            if self.eat(".") {
                e = Expr::Member(Box::new(e), self.ident()?);
            } else if self.eat("[") {
                e = Expr::Index(Box::new(e), Box::new(self.beside(Self::expr)?));
                self.expect("]")?;
            } else if self.eat("++") {
                e = Expr::Step("++", false, Box::new(e));
            } else if self.eat("--") {
                e = Expr::Step("--", false, Box::new(e));
            } else {
                return Ok(e);
            }
            self.link()?;
        }
    }
}
