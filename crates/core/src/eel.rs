//! The MilkDrop expression language (NS-EEL2 dialect).
//!
//! Source is parsed straight to a slot-resolved expression tree, which
//! [`Context::run`] evaluates. In a browser, [`machine`] then compiles the tree
//! to WebAssembly, which is faster. Semantics follow milkslop's engine: closefact
//! comparisons, integer `%`, 64-bit `&` and `|`, short-circuit `&&` and `||`.

use std::collections::HashMap;

#[cfg(target_arch = "wasm32")]
#[path = "machine.rs"]
pub mod machine;

/// Values within this of zero count as zero, and as equal.
pub const CLOSEFACT: f64 = 0.00001;
const MAX_LOOP: f64 = 1_048_576.0;
/// Loop iterations allowed per frame across all of a preset's code.
pub const FRAME_LOOP_BUDGET: i64 = 20_000_000;
const BLOCK: usize = 65_536;
const MAX_BLOCKS: usize = 128;
const MEM_SIZE: f64 = (BLOCK * MAX_BLOCKS) as f64;
/// Presets are untrusted, so bound the recursion they can cause.
const MAX_DEPTH: u32 = 1_000;
const MAX_NESTING: u32 = 100;

fn truthy(x: f64) -> bool {
    x.abs() > CLOSEFACT
}
fn flag(b: bool) -> f64 {
    b as u8 as f64
}

/// Sparse, zero-initialised RAM: `megabuf` and `gmegabuf`.
#[derive(Default)]
pub struct Memory {
    blocks: Vec<Option<Box<[f64]>>>,
}

impl Memory {
    fn addr(i: f64) -> Option<usize> {
        let i = i.floor();
        (0.0..MEM_SIZE).contains(&i).then_some(i as usize)
    }
    pub fn get(&self, i: f64) -> f64 {
        Self::addr(i).map_or(0.0, |a| self.at(a))
    }
    fn at(&self, a: usize) -> f64 {
        match self.blocks.get(a / BLOCK) {
            Some(Some(b)) => b[a % BLOCK],
            _ => 0.0,
        }
    }
    pub fn set(&mut self, i: f64, v: f64) {
        if let Some(a) = Self::addr(i) {
            self.put(a, v);
        }
    }
    fn put(&mut self, a: usize, v: f64) {
        let bi = a / BLOCK;
        // zero is already what an unallocated block reads as
        if v.to_bits() == 0 && !matches!(self.blocks.get(bi), Some(Some(_))) {
            return;
        }
        if self.blocks.len() <= bi {
            self.blocks.resize_with(bi + 1, || None);
        }
        self.blocks[bi].get_or_insert_with(|| vec![0.0; BLOCK].into())[a % BLOCK] = v;
    }
    fn memset(&mut self, dest: f64, v: f64, len: f64) {
        if !dest.is_finite() || !(len > 0.0) {
            return;
        }
        let start = dest.floor().max(0.0);
        let end = (dest.floor() + len.floor()).min(MEM_SIZE);
        if end > start {
            for a in start as usize..end as usize {
                self.put(a, v);
            }
        }
    }
    fn memcpy(&mut self, dest: f64, src: f64, len: f64) {
        if !dest.is_finite() || !src.is_finite() || !(len > 0.0) {
            return;
        }
        let (mut d, mut s, mut n) = (dest.floor(), src.floor(), len.floor());
        if d < 0.0 {
            s -= d;
            n += d;
            d = 0.0;
        }
        n = n.min(MEM_SIZE - d);
        if n <= 0.0 {
            return;
        }
        let n = n as usize;
        let mut copy = |k: usize| {
            let v = self.get(s + k as f64);
            self.set(d + k as f64, v);
        };
        if d < s {
            (0..n).for_each(&mut copy);
        } else {
            (0..n).rev().for_each(&mut copy);
        }
    }
}

/// State shared by every context: `gmegabuf`, `reg00`..`reg99`, the random
/// source and the frame's remaining loop allowance.
pub struct Globals {
    pub mem: Memory,
    pub regs: [f64; 100],
    pub loop_budget: i64,
    rng: u64,
}

impl Globals {
    /// Create globals whose random numbers are reproducible from `seed`.
    pub fn new(seed: u64) -> Self {
        Self {
            mem: Memory::default(),
            regs: [0.0; 100],
            loop_budget: FRAME_LOOP_BUDGET,
            rng: seed,
        }
    }
    /// Refill the loop allowance. Call once per frame.
    pub fn begin_frame(&mut self) {
        self.loop_budget = FRAME_LOOP_BUDGET;
    }
    /// Uniform random number in `[0, 1)` (SplitMix64).
    pub fn random(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// The `rand` function. Its results are whole: presets write
    /// `rand(101) * 0.01`.
    fn rand(&mut self, max: f64) -> f64 {
        (self.random() * max.floor().max(1.0)).floor()
    }
    /// How many times to run a loop that asks for `n`.
    fn loop_count(&mut self, n: f64) -> i64 {
        let n = n.floor().min(MAX_LOOP);
        let n = if n > 0.0 { n as i64 } else { 0 }.min(self.loop_budget.max(0));
        self.loop_budget -= n;
        n
    }
    /// Whether `memset` or `memcpy` may write `n` numbers from `dest`. The ones
    /// inside the memory use up some of the loop allowance, because a loop can
    /// ask for them again and again.
    fn bulk(&mut self, dest: f64, n: f64) -> bool {
        let end = (dest + n).min(MEM_SIZE);
        let cost = ((end - dest.max(0.0)).max(0.0) / 32.0) as i64;
        let enough = cost <= self.loop_budget;
        if enough {
            self.loop_budget -= cost;
        }
        enough
    }
    /// Whether a `while` loop goes on after its body gives `v`.
    fn go_on(&mut self, v: f64) -> bool {
        self.loop_budget -= 1;
        truthy(v) && self.loop_budget > 0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    BitOr,
    BitAnd,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Atan2,
    Min,
    Max,
    Sigmoid,
    Band,
    Bor,
}

impl Bin {
    fn apply(self, a: f64, b: f64) -> f64 {
        match self {
            Bin::Add => a + b,
            Bin::Sub => a - b,
            Bin::Mul => a * b,
            Bin::Div => a / b,
            Bin::Mod => {
                let d = b.abs().round();
                if d == 0.0 {
                    0.0
                } else {
                    a.abs().round() % d
                }
            }
            Bin::Pow => a.powf(b),
            Bin::BitOr => (a.round() as i64 | b.round() as i64) as f64,
            Bin::BitAnd => (a.round() as i64 & b.round() as i64) as f64,
            Bin::Eq => flag((a - b).abs() <= CLOSEFACT),
            Bin::Ne => flag((a - b).abs() > CLOSEFACT),
            Bin::Lt => flag(a < b),
            Bin::Gt => flag(a > b),
            Bin::Le => flag(a <= b),
            Bin::Ge => flag(a >= b),
            Bin::Atan2 => a.atan2(b),
            Bin::Min => a.min(b),
            Bin::Max => a.max(b),
            Bin::Sigmoid => {
                let t = 1.0 + (-a * b).exp();
                if t.abs() > CLOSEFACT {
                    1.0 / t
                } else {
                    0.0
                }
            }
            Bin::Band => flag(truthy(a) && truthy(b)),
            Bin::Bor => flag(truthy(a) || truthy(b)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Un {
    Neg,
    Not,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sqrt,
    Sqr,
    Exp,
    Log,
    Log10,
    Abs,
    Floor,
    Ceil,
    Sign,
    InvSqrt,
    Int,
}

impl Un {
    fn apply(self, x: f64) -> f64 {
        match self {
            Un::Neg => -x,
            Un::Not => flag(!truthy(x)),
            Un::Sin => x.sin(),
            Un::Cos => x.cos(),
            Un::Tan => x.tan(),
            Un::Asin => x.asin(),
            Un::Acos => x.acos(),
            Un::Atan => x.atan(),
            Un::Sqrt => x.sqrt(),
            Un::Sqr => x * x,
            Un::Exp => x.exp(),
            Un::Log => x.ln(),
            Un::Log10 => x.log10(),
            Un::Abs => x.abs(),
            Un::Floor => x.floor(),
            Un::Ceil => x.ceil(),
            Un::Sign => flag(x > 0.0) - flag(x < 0.0),
            Un::InvSqrt => 1.0 / x.sqrt(),
            Un::Int => x.trunc(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Local,
    Global,
}

enum Expr {
    Num(f64),
    Var(usize),
    Reg(usize),
    Mem(Space, Box<Expr>),
    Un(Un, Box<Expr>),
    Bin(Bin, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Block(Vec<Expr>),
    /// `op` is `None` for plain `=`.
    Assign(Option<Bin>, Box<Expr>, Box<Expr>),
    Loop(Box<Expr>, Box<Expr>),
    While(Box<Expr>),
    Memset(Box<[Expr; 3]>),
    Memcpy(Box<[Expr; 3]>),
    Free(Box<Expr>),
    Rand(Box<Expr>),
}

/// A compiled code block, bound to the [`Context`] that compiled it.
pub struct Program {
    tree: Expr,
    /// How many variables its [`Context`] had, which is more than it can use.
    slots: usize,
    #[cfg(target_arch = "wasm32")]
    machine: Option<machine::Machine>,
}

/// A variable pool plus private `megabuf`. Blocks compiled against one context
/// share its variables.
#[derive(Default)]
pub struct Context {
    /// Variable values, indexed by the slots [`Context::slot`] returns.
    pub vars: Vec<f64>,
    names: HashMap<String, usize>,
    mem: Memory,
}

impl Context {
    /// The slot of a (lower-case) variable, created as 0 if new.
    pub fn slot(&mut self, name: &str) -> usize {
        if let Some(&i) = self.names.get(name) {
            return i;
        }
        let i = self.vars.len();
        self.vars.push(0.0);
        self.names.insert(name.to_owned(), i);
        i
    }
    pub fn slots<const N: usize>(&mut self, names: [&str; N]) -> [usize; N] {
        names.map(|n| self.slot(n))
    }
    pub fn get(&self, name: &str) -> f64 {
        self.names.get(name).map_or(0.0, |&i| self.vars[i])
    }
    pub fn set(&mut self, name: &str, v: f64) {
        let i = self.slot(name);
        self.vars[i] = v;
    }

    pub fn compile(&mut self, src: &str) -> Result<Program, String> {
        let toks = tokenize(src)?;
        let mut p = Parser {
            toks,
            pos: 0,
            nesting: 0,
            ctx: self,
        };
        let e = p.statements(&[Tok::Eof])?;
        p.expect(Tok::Eof)?;
        Ok(Program {
            tree: e.e,
            slots: self.vars.len(),
            #[cfg(target_arch = "wasm32")]
            machine: None,
        })
    }

    /// Compile what can be compiled, skipping broken statements as MilkDrop
    /// does. Also returns the first error, if there was one.
    pub fn compile_what_works(&mut self, src: &str) -> (Option<Program>, Option<String>) {
        let error = match self.compile(src) {
            Ok(p) => return (Some(p), None),
            Err(e) => e,
        };
        let mut open = 0;
        let good: Vec<&str> = src
            .split(|c| {
                open += "([".contains(c) as i32 - ")]".contains(c) as i32;
                c == ';' && open <= 0
            })
            .filter(|s| self.compile(s).is_ok())
            .collect();
        (self.compile(&good.join(";")).ok(), Some(error))
    }

    pub fn run(&mut self, p: &Program, g: &mut Globals) -> f64 {
        // compiled programs do not check this themselves
        assert!(p.slots <= self.vars.len(), "a program of another context");
        #[cfg(target_arch = "wasm32")]
        if let Some(m) = &p.machine {
            return m.run(&mut self.vars, &mut self.mem, g);
        }
        self.eval(&p.tree, g)
    }

    fn read(&self, s: Space, a: f64, g: &Globals) -> f64 {
        match s {
            Space::Local => self.mem.get(a),
            Space::Global => g.mem.get(a),
        }
    }
    fn write(&mut self, s: Space, a: f64, v: f64, g: &mut Globals) {
        match s {
            Space::Local => self.mem.set(a, v),
            Space::Global => g.mem.set(a, v),
        }
    }

    fn eval(&mut self, e: &Expr, g: &mut Globals) -> f64 {
        match e {
            Expr::Num(v) => *v,
            Expr::Var(i) => self.vars[*i],
            Expr::Reg(i) => g.regs[*i],
            Expr::Mem(s, a) => {
                let a = self.eval(a, g);
                self.read(*s, a, g)
            }
            Expr::Un(f, x) => f.apply(self.eval(x, g)),
            Expr::Bin(op, a, b) => {
                let a = self.eval(a, g);
                let b = self.eval(b, g);
                op.apply(a, b)
            }
            Expr::And(a, b) => flag(truthy(self.eval(a, g)) && truthy(self.eval(b, g))),
            Expr::Or(a, b) => flag(truthy(self.eval(a, g)) || truthy(self.eval(b, g))),
            Expr::If(c, t, f) => {
                if truthy(self.eval(c, g)) {
                    self.eval(t, g)
                } else {
                    self.eval(f, g)
                }
            }
            Expr::Block(body) => {
                let mut v = 0.0;
                for s in body {
                    v = self.eval(s, g);
                }
                v
            }
            Expr::Assign(op, target, value) => self.assign(*op, target, value, g),
            Expr::Loop(count, body) => {
                let n = self.eval(count, g);
                let n = g.loop_count(n);
                let mut v = 0.0;
                for _ in 0..n {
                    v = self.eval(body, g);
                }
                v
            }
            Expr::While(body) => {
                let mut guard = MAX_LOOP as i64;
                loop {
                    let v = self.eval(body, g);
                    guard -= 1;
                    if !g.go_on(v) || guard <= 0 {
                        return v;
                    }
                }
            }
            Expr::Memset(a) => {
                let [d, v, n] = [0, 1, 2].map(|i| self.eval(&a[i], g));
                if g.bulk(d, n) {
                    self.mem.memset(d, v, n);
                }
                d
            }
            Expr::Memcpy(a) => {
                let [d, s, n] = [0, 1, 2].map(|i| self.eval(&a[i], g));
                if g.bulk(d, n) {
                    self.mem.memcpy(d, s, n);
                }
                d
            }
            Expr::Free(a) => {
                self.eval(a, g);
                self.mem = Memory::default();
                0.0
            }
            Expr::Rand(a) => {
                let max = self.eval(a, g);
                g.rand(max)
            }
        }
    }

    fn assign(&mut self, op: Option<Bin>, target: &Expr, value: &Expr, g: &mut Globals) -> f64 {
        match target {
            Expr::Mem(s, a) => {
                let a = self.eval(a, g);
                let v = match op {
                    None => self.eval(value, g),
                    Some(op) => {
                        let old = self.read(*s, a, g);
                        op.apply(old, self.eval(value, g))
                    }
                };
                let v = storable(v);
                self.write(*s, a, v, g);
                v
            }
            _ => {
                let v = match op {
                    None => self.eval(value, g),
                    Some(op) => {
                        let old = self.eval(target, g);
                        op.apply(old, self.eval(value, g))
                    }
                };
                let v = storable(v);
                match target {
                    Expr::Var(i) => self.vars[*i] = v,
                    Expr::Reg(i) => g.regs[*i] = v,
                    _ => unreachable!("the parser only builds assignable targets"),
                }
                v
            }
        }
    }
}

/// NS-EEL stores zero in place of anything infinite, tiny or not a number.
/// Presets rely on it to recover from dividing by zero.
fn storable(v: f64) -> f64 {
    if v.is_normal() {
        v
    } else {
        0.0
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(&'static str),
    Eof,
}

const OPS: [&str; 30] = [
    "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "^=", "|=", "&=", "+", "-",
    "*", "/", "%", "^", "&", "|", "=", "<", ">", "!", "?", ":", "(", ")",
];
const PUNCT: [&str; 4] = ["[", "]", ",", ";"];

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let digits = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() || c == 0x0b {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            i += 2;
            while i < b.len() && !b[i..].starts_with(b"*/") {
                i += 1;
            }
            i += 2;
        } else if b[i..].starts_with(b"0x") || b[i..].starts_with(b"0X") {
            let mut j = i + 2;
            let mut v = 0.0;
            while let Some(d) = b.get(j).and_then(|c| (*c as char).to_digit(16)) {
                v = v * 16.0 + d as f64;
                j += 1;
            }
            out.push(Tok::Num(v));
            i = j;
        } else if c.is_ascii_digit()
            || (c == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let mut j = digits(i);
            if b.get(j) == Some(&b'.') {
                j = digits(j + 1);
            }
            if matches!(b.get(j), Some(b'e' | b'E')) {
                let k = j + 1 + matches!(b.get(j + 1), Some(b'+' | b'-')) as usize;
                if digits(k) > k {
                    j = digits(k);
                }
            }
            out.push(Tok::Num(src[i..j].parse().map_err(|e| format!("{e}"))?));
            i = j;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(src[s..i].to_ascii_lowercase()));
        } else if let Some(op) = OPS
            .iter()
            .chain(&PUNCT)
            .find(|op| b[i..].starts_with(op.as_bytes()))
        {
            out.push(Tok::Op(op));
            i += op.len();
        } else {
            return Err(format!("unexpected character at byte {i}"));
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

/// An expression and the height of its tree.
struct Node {
    e: Expr,
    depth: u32,
}

struct Parser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    nesting: u32,
    ctx: &'a mut Context,
}

type Res = Result<Node, String>;

fn node(e: Expr, depth: u32) -> Res {
    if depth > MAX_DEPTH {
        return Err("expression is too deeply nested".into());
    }
    Ok(Node { e, depth })
}

/// Build a unary node, folding a constant operand.
fn unary(f: Un, x: Node) -> Res {
    match x.e {
        Expr::Num(v) => node(Expr::Num(f.apply(v)), 1),
        e => node(Expr::Un(f, e.into()), x.depth + 1),
    }
}
/// Build a binary node, folding constant operands.
fn binary(op: Bin, a: Node, b: Node) -> Res {
    match (a.e, b.e) {
        (Expr::Num(x), Expr::Num(y)) => node(Expr::Num(op.apply(x, y)), 1),
        (x, y) => node(Expr::Bin(op, x.into(), y.into()), a.depth.max(b.depth) + 1),
    }
}

fn binding(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "&" => 4,
        "==" | "!=" => 5,
        "<" | ">" | "<=" | ">=" => 6,
        "+" | "-" => 7,
        "*" | "/" | "%" => 8,
        _ => return None,
    })
}
fn bin_op(op: &str) -> Option<Bin> {
    Some(match op {
        "+" => Bin::Add,
        "-" => Bin::Sub,
        "*" => Bin::Mul,
        "/" => Bin::Div,
        "%" => Bin::Mod,
        "^" => Bin::Pow,
        "|" => Bin::BitOr,
        "&" => Bin::BitAnd,
        "==" => Bin::Eq,
        "!=" => Bin::Ne,
        "<" => Bin::Lt,
        ">" => Bin::Gt,
        "<=" => Bin::Le,
        ">=" => Bin::Ge,
        _ => return None,
    })
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos]
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn eat(&mut self, op: &'static str) -> bool {
        let hit = *self.peek() == Tok::Op(op);
        if hit {
            self.next();
        }
        hit
    }
    fn expect(&mut self, t: Tok) -> Result<(), String> {
        let got = self.next();
        if got == t {
            Ok(())
        } else {
            Err(format!("expected {t:?} but found {got:?}"))
        }
    }

    fn statements(&mut self, stop: &[Tok]) -> Res {
        let mut body = Vec::new();
        let mut depth = 0;
        while !stop.contains(self.peek()) {
            if self.eat(";") {
                continue;
            }
            let n = self.assignment()?;
            depth = depth.max(n.depth);
            body.push(n.e);
            if !self.eat(";") {
                break;
            }
        }
        match body.len() {
            0 => node(Expr::Num(0.0), 1),
            1 => node(body.pop().unwrap(), depth),
            _ => node(Expr::Block(body), depth + 1),
        }
    }

    fn assignment(&mut self) -> Res {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err("expression is too deeply nested".into());
        }
        let r = self.assignment_inner();
        self.nesting -= 1;
        r
    }

    fn assignment_inner(&mut self) -> Res {
        let left = self.ternary()?;
        let op = match self.peek() {
            Tok::Op("=") => None,
            Tok::Op(o) if o.len() == 2 && o.ends_with('=') && !"=!<>".contains(&o[..1]) => {
                bin_op(&o[..1])
            }
            _ => return Ok(left),
        };
        self.next();
        let value = self.assignment()?;
        if !matches!(left.e, Expr::Var(_) | Expr::Reg(_) | Expr::Mem(..)) {
            return Err("invalid assignment target".into());
        }
        let d = left.depth.max(value.depth) + 1;
        node(Expr::Assign(op, left.e.into(), value.e.into()), d)
    }

    fn ternary(&mut self) -> Res {
        let c = self.binary(1)?;
        if !self.eat("?") {
            return Ok(c);
        }
        let t = self.assignment()?;
        self.expect(Tok::Op(":"))?;
        let f = self.assignment()?;
        let d = c.depth.max(t.depth).max(f.depth) + 1;
        node(Expr::If(c.e.into(), t.e.into(), f.e.into()), d)
    }

    fn binary(&mut self, min: u8) -> Res {
        let mut left = self.unary()?;
        while let Tok::Op(op) = *self.peek() {
            let Some(prec) = binding(op).filter(|p| *p >= min) else {
                break;
            };
            self.next();
            let right = self.binary(prec + 1)?;
            let d = left.depth.max(right.depth) + 1;
            left = match op {
                "&&" => node(Expr::And(left.e.into(), right.e.into()), d)?,
                "||" => node(Expr::Or(left.e.into(), right.e.into()), d)?,
                _ => binary(bin_op(op).unwrap(), left, right)?,
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Res {
        // collected in a loop, so `-----x` cannot recurse without bound
        let mut ops = Vec::new();
        while let Tok::Op(op @ ("-" | "+" | "!")) = *self.peek() {
            ops.push(op);
            self.next();
        }
        let mut x = self.power()?;
        for op in ops.into_iter().rev() {
            x = match op {
                "-" => unary(Un::Neg, x)?,
                "!" => unary(Un::Not, x)?,
                _ => x,
            };
        }
        Ok(x)
    }

    /// `^` binds tighter than unary minus and associates to the right.
    fn power(&mut self) -> Res {
        let base = self.postfix()?;
        if !self.eat("^") {
            return Ok(base);
        }
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err("expression is too deeply nested".into());
        }
        let exp = self.unary()?;
        self.nesting -= 1;
        binary(Bin::Pow, base, exp)
    }

    fn postfix(&mut self) -> Res {
        let mut n = self.primary()?;
        while self.eat("[") {
            let off = if *self.peek() == Tok::Op("]") {
                node(Expr::Num(0.0), 1)?
            } else {
                self.assignment()?
            };
            self.expect(Tok::Op("]"))?;
            let a = binary(Bin::Add, n, off)?;
            n = node(Expr::Mem(Space::Local, a.e.into()), a.depth + 1)?;
        }
        Ok(n)
    }

    fn primary(&mut self) -> Res {
        match self.next() {
            Tok::Num(v) => node(Expr::Num(v), 1),
            Tok::Op("(") => {
                let n = self.statements(&[Tok::Op(")")])?;
                self.expect(Tok::Op(")"))?;
                Ok(n)
            }
            Tok::Ident(name) if *self.peek() == Tok::Op("(") => {
                self.next();
                let mut args = Vec::new();
                if *self.peek() != Tok::Op(")") {
                    loop {
                        args.push(self.statements(&[Tok::Op(","), Tok::Op(")")])?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                self.expect(Tok::Op(")"))?;
                call(&name, args)
            }
            Tok::Ident(name) => {
                let reg = name.strip_prefix("reg").filter(|d| d.len() == 2);
                match reg.and_then(|d| d.parse().ok()) {
                    Some(i) => node(Expr::Reg(i), 1),
                    None => node(Expr::Var(self.ctx.slot(&name)), 1),
                }
            }
            t => Err(format!("unexpected {t:?}")),
        }
    }
}

fn unary_fn(name: &str) -> Option<Un> {
    Some(match name {
        "sin" => Un::Sin,
        "cos" => Un::Cos,
        "tan" => Un::Tan,
        "asin" => Un::Asin,
        "acos" => Un::Acos,
        "atan" => Un::Atan,
        "sqrt" => Un::Sqrt,
        "sqr" => Un::Sqr,
        "exp" => Un::Exp,
        "log" => Un::Log,
        "log10" => Un::Log10,
        "abs" => Un::Abs,
        "floor" => Un::Floor,
        "ceil" => Un::Ceil,
        "sign" => Un::Sign,
        "invsqrt" => Un::InvSqrt,
        "int" => Un::Int,
        "bnot" => Un::Not,
        _ => return None,
    })
}

fn call(name: &str, args: Vec<Node>) -> Res {
    let un = unary_fn(name);
    let bin = match name {
        "atan2" => Some(Bin::Atan2),
        "pow" => Some(Bin::Pow),
        "min" => Some(Bin::Min),
        "max" => Some(Bin::Max),
        "sigmoid" => Some(Bin::Sigmoid),
        "band" => Some(Bin::Band),
        "bor" => Some(Bin::Bor),
        "above" => Some(Bin::Gt),
        "below" => Some(Bin::Lt),
        "equal" => Some(Bin::Eq),
        _ => None,
    };
    let want = match name {
        _ if un.is_some() => 1,
        _ if bin.is_some() => 2,
        "megabuf" | "_mem" | "gmegabuf" | "_gmem" | "gmem" | "freembuf" | "rand" | "while" => 1,
        "loop" | "exec2" => 2,
        "if" | "exec3" | "memset" | "memcpy" => 3,
        _ => return Err(format!("unknown function '{name}'")),
    };
    if args.len() != want {
        return Err(format!(
            "{name}() expects {want} argument(s), got {}",
            args.len()
        ));
    }
    let d = args.iter().map(|a| a.depth).max().unwrap_or(0) + 1;
    let mut it = args.into_iter();
    let mut n = || it.next().unwrap();
    if let Some(f) = un {
        return unary(f, n());
    }
    if let Some(op) = bin {
        let a = n();
        return binary(op, a, n());
    }
    let mut b = || Box::new(n().e);
    let e = match name {
        "megabuf" | "_mem" => Expr::Mem(Space::Local, b()),
        "gmegabuf" | "_gmem" | "gmem" => Expr::Mem(Space::Global, b()),
        "freembuf" => Expr::Free(b()),
        "rand" => Expr::Rand(b()),
        "while" => Expr::While(b()),
        "loop" => Expr::Loop(b(), b()),
        "if" => Expr::If(b(), b(), b()),
        "exec2" => Expr::Block(vec![*b(), *b()]),
        "exec3" => Expr::Block(vec![*b(), *b(), *b()]),
        "memset" => Expr::Memset(Box::new([*b(), *b(), *b()])),
        "memcpy" => Expr::Memcpy(Box::new([*b(), *b(), *b()])),
        _ => unreachable!("checked above"),
    };
    node(e, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(code: &str, vars: &[(&str, f64)]) -> f64 {
        let mut c = Context::default();
        for (k, v) in vars {
            c.set(k, *v);
        }
        let p = c.compile(code).unwrap_or_else(|e| panic!("{code}: {e}"));
        c.run(&p, &mut Globals::new(1))
    }

    /// The cases from milkslop's `eel.test.ts`.
    #[test]
    fn matches_milkslop() {
        for (code, want) in [
            ("2 + 3 * 4", 14.0),
            ("(2 + 3) * 4", 20.0),
            ("10 - 2 - 3", 5.0),
            ("8 / 4 / 2", 1.0),
            ("2 * 3 ^ 2", 18.0),
            ("-2 ^ 2", -4.0),
            ("2 ^ -1", 0.5),
            ("3 - -2", 5.0),
            (".5 + .25", 0.75),
            ("0x10 + 1", 17.0),
            ("1e3", 1000.0),
            ("7 % 3", 1.0),
            ("-7 % 3", 1.0),
            ("5 % 0", 0.0),
            ("6 & 3", 2.0),
            ("6 | 1", 7.0),
            ("1 == 1.000005", 1.0),
            ("1 == 1.00002", 0.0),
            ("2 >= 3", 0.0),
            ("0 || 5", 1.0),
            ("1 && 0", 0.0),
            ("bor(0, 0.5)", 1.0),
            ("x = y = 3", 3.0),
            ("a = 1; b = 2; a + b", 3.0),
            ("(a = 4; a * a)", 16.0),
            ("int(-3.9)", -3.0),
            ("sign(-4)", -1.0),
            ("sigmoid(0, 1)", 0.5),
            ("above(2, 2)", 0.0),
            ("bnot(0.5)", 0.0),
            ("1 < 0 ? 10 : 20", 20.0),
            ("acc = 0; loop(5, acc = acc + 2); acc", 10.0),
            ("i = 3; n = 0; while(n = n + 1; i = i - 1); n", 3.0),
            ("exec3(1, 2, 3)", 3.0),
            ("megabuf(7) = 10; megabuf(7) += 5; megabuf(7)", 15.0),
            ("megabuf(100)", 0.0),
            ("5[2] = 9; megabuf(7)", 9.0),
            ("a = 5; // set a\n a + 1 /* inline */ + 1", 7.0),
            ("-(2 ^ 3) % 5", 3.0),
            ("memset(3, 7, 2); memcpy(4, 3, 2); megabuf(5)", 7.0),
            ("A = 2; a", 2.0),
        ] {
            let got = with(code, &[]);
            assert!((got - want).abs() < 1e-9, "{code}: got {got}, want {want}");
        }
    }

    #[test]
    fn compound_assignment_on_variables() {
        let v = [("a", 7.0), ("b", 2.0)];
        for (code, want) in [
            ("a += b; a", 9.0),
            ("a -= b; a", 5.0),
            ("a ^= b; a", 49.0),
            ("a %= b; a", 1.0),
            ("a |= b; a", 7.0),
            ("a <= b", 0.0),
            ("a != b", 1.0),
        ] {
            assert_eq!(with(code, &v), want, "{code}");
        }
    }

    #[test]
    fn branches_are_lazy() {
        assert_eq!(with("if(0, a = 1, b = 1); a * 10 + b", &[]), 1.0);
        assert_eq!(with("0 && (ran = 1); ran", &[]), 0.0);
    }

    #[test]
    fn globals_are_shared_between_contexts() {
        let mut g = Globals::new(1);
        let (mut a, mut b) = (Context::default(), Context::default());
        let p = a.compile("gmegabuf(3) = 99; reg05 = 7").unwrap();
        a.run(&p, &mut g);
        let p = b.compile("gmegabuf(3) + reg05").unwrap();
        assert_eq!(b.run(&p, &mut g), 106.0);
    }

    #[test]
    fn runaway_loops_are_bounded() {
        let mut g = Globals::new(1);
        g.loop_budget = 50_000;
        let mut c = Context::default();
        let p = c
            .compile("n = 0; loop(1000000, loop(1000000, n += 1)); n")
            .unwrap();
        assert!(c.run(&p, &mut g) <= 50_000.0);
        g.loop_budget = 50;
        let p = c.compile("n = 0; while(n += 1); n").unwrap();
        assert!(c.run(&p, &mut g) <= 51.0);
        // filling and copying memory count too, or this would take an hour
        for bulk in ["memset(0, 1, 1/0)", "memcpy(1, 0, 8388607)"] {
            g.loop_budget = 600_000;
            let p = c.compile(&format!("loop(1000, {bulk})")).unwrap();
            c.run(&p, &mut g);
            assert!(g.loop_budget < 300_000, "{bulk}");
        }
        // but only for what they write
        g.loop_budget = 1_000;
        for small in [
            "memset(8388607, 1, 9999999)",
            "memcpy(-9999999, 0, 9999999)",
            "memset(0, 1, 9)",
        ] {
            let p = c.compile(small).unwrap();
            c.run(&p, &mut g);
            assert_eq!(g.loop_budget, 1_000, "{small}");
        }
    }

    #[test]
    fn hostile_nesting_is_an_error_not_a_crash() {
        for code in [
            "(".repeat(100_000),
            "1+".repeat(100_000) + "a",
            "a+".repeat(100_000) + "a",
            "-".repeat(100_000) + "a",
            "a^".repeat(100_000) + "a",
            "a=".repeat(100_000) + "a",
            "a?".repeat(100_000),
        ] {
            assert!(Context::default().compile(&code).is_err() || code.starts_with('1'));
        }
    }

    #[test]
    fn invalid_results_are_stored_as_zero() {
        assert_eq!(with("x = 0/0; x = x + 1; x", &[]), 1.0);
        assert_eq!(
            with("x = 1/0; megabuf(3) = log(-1); x + megabuf(3)", &[]),
            0.0
        );
        assert_eq!(with("x = 5; x /= 0; x", &[]), 0.0);
    }

    #[test]
    fn broken_statements_do_not_stop_the_others() {
        let mut c = Context::default();
        let (p, error) = c.compile_what_works("a = 1; b = = 2; c = min(3, 4;5); d = 6");
        assert!(error.is_some());
        c.run(&p.unwrap(), &mut Globals::new(1));
        assert_eq!((c.get("a"), c.get("d")), (1.0, 6.0));
    }

    #[test]
    fn random_numbers_are_whole() {
        let mut g = Globals::new(7);
        let mut c = Context::default();
        let p = c.compile("rand(4)").unwrap();
        let seen: Vec<f64> = (0..200).map(|_| c.run(&p, &mut g)).collect();
        for want in [0.0, 1.0, 2.0, 3.0] {
            assert!(seen.contains(&want));
        }
        assert!(seen.iter().all(|v| v.fract() == 0.0 && *v < 4.0));
    }

    #[test]
    fn random_is_reproducible_and_varies() {
        let run = || {
            let mut g = Globals::new(42);
            let mut c = Context::default();
            let p = c.compile("rand(100)").unwrap();
            [c.run(&p, &mut g), c.run(&p, &mut g)]
        };
        assert_eq!(run(), run());
        assert_ne!(run()[0], run()[1]);
    }

    #[test]
    fn functions_give_the_right_answers() {
        for (code, want) in [
            ("sin(0.5)", 0.5f64.sin()),
            ("cos(0.5)", 0.5f64.cos()),
            ("tan(0.5)", 0.5f64.tan()),
            ("asin(0.5)", 0.5f64.asin()),
            ("acos(0.5)", 0.5f64.acos()),
            ("atan(2)", 2f64.atan()),
            ("atan2(1, -1)", 1f64.atan2(-1.0)),
            ("sqrt(9)", 3.0),
            ("sqr(-3)", 9.0),
            ("invsqrt(4)", 0.5),
            ("exp(1)", 1f64.exp()),
            ("log(exp(2))", 2.0),
            ("log10(1000)", 3.0),
            ("abs(-2.5)", 2.5),
            ("floor(-2.5)", -3.0),
            ("ceil(-2.5)", -2.0),
            ("sign(0)", 0.0),
            ("sign(9)", 1.0),
            ("pow(2, 10)", 1024.0),
            ("min(2, -3)", -3.0),
            ("max(2, -3)", 2.0),
            ("sigmoid(1, 0)", 0.5),
            ("band(1, 0)", 0.0),
            ("band(1, 2)", 1.0),
            ("bor(0, 0)", 0.0),
            ("below(1, 2)", 1.0),
            ("equal(2, 2)", 1.0),
            ("!3", 0.0),
            ("!0", 1.0),
            ("+4", 4.0),
            ("exec2(a = 3, a + 1)", 4.0),
        ] {
            let got = with(code, &[]);
            assert!((got - want).abs() < 1e-9, "{code}: got {got}, want {want}");
        }
    }

    #[test]
    fn memory_stays_in_range() {
        for (code, want) in [
            ("megabuf(-1) = 5; megabuf(-1)", 0.0),
            ("megabuf(8388608) = 5; megabuf(8388608)", 0.0),
            ("megabuf(1/0) = 5; megabuf(1/0)", 0.0),
            ("5[] = 2; megabuf(5)", 2.0),
            // a fill that starts before the beginning loses only that part
            ("memset(-2, 5, 4); megabuf(1) * 10 + megabuf(2)", 50.0),
            ("memset(8388607, 5, 99); megabuf(8388607)", 5.0),
            ("memset(0, 5, -1); megabuf(0)", 0.0),
            ("memset(1/0, 5, 3)*0 + megabuf(0)", f64::NAN),
            ("memset(0, 5, 3); memset(1, 0, 1); megabuf(1)", 0.0),
            // zero keeps its sign
            (
                "megabuf(0) = 0; memset(0, -0, 1); atan2(megabuf(0), -1)",
                -std::f64::consts::PI,
            ),
            // copies may overlap in either direction
            (
                "0[] = 1; 1[] = 2; 2[] = 3; memcpy(1, 0, 2); 1[] * 10 + 2[]",
                12.0,
            ),
            (
                "0[] = 1; 1[] = 2; 2[] = 3; memcpy(0, 1, 2); 0[] * 10 + 1[]",
                23.0,
            ),
            ("1[] = 7; memcpy(-1, 0, 3); 0[]", 7.0),
            ("0[] = 7; memcpy(5, 0, 0); memcpy(-9, 0, 3); 5[]", 0.0),
            ("0[] = 7; memcpy(5, 1/0, 1); 5[]", 0.0),
            ("0[] = 7; freembuf(0); 0[]", 0.0),
        ] {
            let got = with(code, &[]);
            assert!(
                got == want || got.is_nan() && want.is_nan(),
                "{code}: {got}"
            );
        }
    }

    #[test]
    fn mistakes_are_explained() {
        for (code, want) in [
            ("nonsense(1)", "unknown function 'nonsense'"),
            ("sin(1, 2)", "sin() expects 1 argument(s), got 2"),
            ("rand()", "rand() expects 1 argument(s), got 0"),
            ("if(1, 2)", "if() expects 3 argument(s), got 2"),
        ] {
            let error = Context::default().compile(code).err().expect(code);
            assert!(error.contains(want), "{code}: {error}");
        }
        for code in ["1 +", "(1", "3[1", "1 = 2", "a = ;)"] {
            assert!(Context::default().compile(code).is_err(), "{code}");
        }
    }
}
