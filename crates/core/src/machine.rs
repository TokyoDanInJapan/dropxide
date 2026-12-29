//! Compiles equations to WebAssembly, so that they need not be interpreted.
//!
//! A preset's programs become one small module. It shares this module's memory,
//! and calls back into it for the functions that WebAssembly lacks. Each
//! finished program goes in this module's function table, where Rust can call
//! it like any other function pointer.
//!
//! The results must match [`Context::eval`](super::Context) bit for bit.
//! `scripts/check-equations.sh` compares the two.

use super::{storable, Bin, Expr, Globals, Memory, Program, Space, Un, CLOSEFACT, MAX_LOOP};
use js_sys::{Function, Object, Reflect, WebAssembly};
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{offset_of, transmute};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

const I32: u8 = 0x7f;
const F64: u8 = 0x7c;
const VOID: u8 = 0x40;

/// Function signatures, in the order the module declares them.
const TYPES: [(&[u8], u8); 8] = [
    (&[F64], F64),
    (&[F64, F64], F64),
    (&[I32, F64], F64),
    (&[I32, F64, F64], F64),
    (&[I32, F64, F64, F64], F64),
    (&[I32, F64], I32),
    (&[I32, I32, I32], F64),
    (&[I32, F64, F64, F64, I32], F64),
];
/// Type [`ENTRY`] of [`TYPES`]: variables, private memory and globals.
type Entry = unsafe extern "C" fn(*mut f64, *mut Memory, *mut Globals) -> f64;
const ENTRY: u8 = 6;
const VARS: u32 = 0;
const MEM: u32 = 1;
const GLOBALS: u32 = 2;

mod op {
    pub const LOOP: u8 = 0x03;
    pub const IF: u8 = 0x04;
    pub const ELSE: u8 = 0x05;
    pub const END: u8 = 0x0b;
    pub const BR_IF: u8 = 0x0d;
    pub const CALL: u8 = 0x10;
    pub const DROP: u8 = 0x1a;
    pub const SELECT: u8 = 0x1b;
    pub const GET: u8 = 0x20;
    pub const SET: u8 = 0x21;
    pub const TEE: u8 = 0x22;
    pub const F64_LOAD: u8 = 0x2b;
    pub const F64_STORE: u8 = 0x39;
    pub const I32_CONST: u8 = 0x41;
    pub const F64_CONST: u8 = 0x44;
    pub const I32_EQZ: u8 = 0x45;
    pub const F64_LT: u8 = 0x63;
    pub const F64_GT: u8 = 0x64;
    pub const F64_LE: u8 = 0x65;
    pub const F64_GE: u8 = 0x66;
    pub const I32_ADD: u8 = 0x6a;
    pub const I32_SUB: u8 = 0x6b;
    pub const I32_AND: u8 = 0x71;
    pub const I32_OR: u8 = 0x72;
    pub const F64_ABS: u8 = 0x99;
    pub const F64_NEG: u8 = 0x9a;
    pub const F64_CEIL: u8 = 0x9b;
    pub const F64_FLOOR: u8 = 0x9c;
    pub const F64_TRUNC: u8 = 0x9d;
    pub const F64_SQRT: u8 = 0x9f;
    pub const F64_ADD: u8 = 0xa0;
    pub const F64_SUB: u8 = 0xa1;
    pub const F64_MUL: u8 = 0xa2;
    pub const F64_DIV: u8 = 0xa3;
    pub const F64_FROM_I32: u8 = 0xb8;
}

/// A function in this module for equations to call: its table index, and its
/// index in [`TYPES`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Helper(usize, u8);

fn un_helper(op: Un) -> Helper {
    macro_rules! table {
        ($($name:ident)*) => { match op { $(Un::$name => {
            extern "C" fn f(x: f64) -> f64 { Un::$name.apply(x) }
            f as extern "C" fn(f64) -> f64
        })* } };
    }
    let f = table!(Neg Not Sin Cos Tan Asin Acos Atan Sqrt Sqr Exp Log Log10 Abs Floor Ceil Sign InvSqrt Int);
    Helper(f as usize, 0)
}
fn bin_helper(op: Bin) -> Helper {
    macro_rules! table {
        ($($name:ident)*) => { match op { $(Bin::$name => {
            extern "C" fn f(a: f64, b: f64) -> f64 { Bin::$name.apply(a, b) }
            f as extern "C" fn(f64, f64) -> f64
        })* } };
    }
    let f = table!(Add Sub Mul Div Mod Pow BitOr BitAnd Eq Ne Lt Gt Le Ge Atan2 Min Max Sigmoid Band Bor);
    Helper(f as usize, 1)
}

// References are safe in these signatures: `run` passes pointers made from
// exclusive borrows of separate objects, and the equations only hand them on.
extern "C" fn mem_get(m: &Memory, a: f64) -> f64 {
    m.get(a)
}
extern "C" fn mem_put(m: &mut Memory, a: f64, v: f64) -> f64 {
    let v = storable(v);
    m.set(a, v);
    v
}
extern "C" fn mem_set(m: &mut Memory, d: f64, v: f64, n: f64, g: &mut Globals) -> f64 {
    if g.bulk(d, n) {
        m.memset(d, v, n);
    }
    d
}
extern "C" fn mem_copy(m: &mut Memory, d: f64, s: f64, n: f64, g: &mut Globals) -> f64 {
    if g.bulk(d, n) {
        m.memcpy(d, s, n);
    }
    d
}
extern "C" fn mem_free(m: &mut Memory, _: f64) -> f64 {
    *m = Memory::default();
    0.0
}
extern "C" fn rand(g: &mut Globals, m: f64) -> f64 {
    g.rand(m)
}
extern "C" fn loop_count(g: &mut Globals, n: f64) -> i32 {
    g.loop_count(n) as i32
}
extern "C" fn go_on(g: &mut Globals, v: f64) -> i32 {
    g.go_on(v) as i32
}

fn number(out: &mut Vec<u8>, mut n: u32) {
    while n > 0x7f {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}
fn text(out: &mut Vec<u8>, s: &str) {
    number(out, s.len() as u32);
    out.extend(s.bytes());
}
fn section(out: &mut Vec<u8>, id: u8, count: usize, body: &[u8]) {
    let mut n = Vec::new();
    number(&mut n, count as u32);
    out.push(id);
    number(out, (n.len() + body.len()) as u32);
    out.extend(n);
    out.extend(body);
}

/// Writes one program. Its variables live in WebAssembly locals while it runs.
struct Writer<'a> {
    code: Vec<u8>,
    helpers: &'a mut Vec<Helper>,
    /// The types of the locals after the three arguments.
    locals: Vec<u8>,
    /// The local that holds each variable, and whether the program changes it.
    vars: HashMap<usize, (u32, bool)>,
}

impl Writer<'_> {
    fn local(&mut self, ty: u8) -> u32 {
        self.locals.push(ty);
        self.locals.len() as u32 + GLOBALS
    }
    fn var(&mut self, slot: usize, changed: bool) -> u32 {
        if let Some((local, c)) = self.vars.get_mut(&slot) {
            *c |= changed;
            return *local;
        }
        let local = self.local(F64);
        self.vars.insert(slot, (local, changed));
        local
    }
    fn op(&mut self, code: u8) {
        self.code.push(code);
    }
    /// An instruction with one operand.
    fn op1(&mut self, code: u8, n: u32) {
        self.code.push(code);
        number(&mut self.code, n);
    }
    fn f64(&mut self, v: f64) {
        self.op(op::F64_CONST);
        self.code.extend(v.to_le_bytes());
    }
    /// Read or write a number at a fixed distance from a pointer.
    fn access(&mut self, code: u8, offset: usize) {
        self.op1(code, 3); // aligned to 8 bytes
        number(&mut self.code, offset as u32);
    }
    fn call(&mut self, h: Helper) {
        let i = self.helpers.iter().position(|x| *x == h);
        let i = i.unwrap_or_else(|| {
            self.helpers.push(h);
            self.helpers.len() - 1
        });
        self.op1(op::CALL, i as u32);
    }
    fn memory(&mut self, s: Space) {
        match s {
            Space::Local => self.op1(op::GET, MEM),
            Space::Global => {
                self.op1(op::GET, GLOBALS);
                self.i32(offset_of!(Globals, mem) as i32);
                self.op(op::I32_ADD);
            }
        }
    }
    fn i32(&mut self, mut n: i32) {
        self.op(op::I32_CONST);
        while !(-64..64).contains(&n) {
            self.op(n as u8 | 0x80);
            n >>= 7;
        }
        self.op(n as u8 & 0x7f);
    }

    /// Turn the number on the stack into whether it counts as true.
    fn truthy(&mut self) {
        self.op(op::F64_ABS);
        self.f64(CLOSEFACT);
        self.op(op::F64_GT);
    }

    /// Whether `e` is written by [`Writer::condition`].
    fn is_condition(e: &Expr) -> bool {
        use Bin::*;
        match e {
            Expr::Un(op, _) => *op == Un::Not,
            Expr::Bin(op, ..) => matches!(op, Eq | Ne | Lt | Gt | Le | Ge | Band | Bor),
            Expr::And(..) | Expr::Or(..) => true,
            _ => false,
        }
    }

    /// Leave on the stack whether `e` is true, as an integer.
    fn condition(&mut self, e: &Expr) {
        match e {
            Expr::Un(Un::Not, x) => {
                self.condition(x);
                self.op(op::I32_EQZ);
            }
            Expr::And(a, b) | Expr::Or(a, b) => {
                let and = matches!(e, Expr::And(..));
                self.condition(a);
                self.op(op::IF);
                self.op(I32);
                if and {
                    self.condition(b);
                    self.op(op::ELSE);
                    self.i32(0);
                } else {
                    self.i32(1);
                    self.op(op::ELSE);
                    self.condition(b);
                }
                self.op(op::END);
            }
            Expr::Bin(b @ (Bin::Band | Bin::Bor), x, y) => {
                self.condition(x);
                self.condition(y);
                self.op(if *b == Bin::Band {
                    op::I32_AND
                } else {
                    op::I32_OR
                });
            }
            Expr::Bin(b, x, y) if Self::is_condition(e) => {
                self.value(x);
                self.value(y);
                if matches!(b, Bin::Eq | Bin::Ne) {
                    self.op(op::F64_SUB);
                    self.op(op::F64_ABS);
                    self.f64(CLOSEFACT);
                }
                self.op(match b {
                    Bin::Lt => op::F64_LT,
                    Bin::Ne | Bin::Gt => op::F64_GT,
                    Bin::Eq | Bin::Le => op::F64_LE,
                    _ => op::F64_GE,
                });
            }
            _ => {
                self.value(e);
                self.truthy();
            }
        }
    }

    /// Apply `op` to the two numbers on the stack.
    fn binary(&mut self, op: Bin) {
        match op {
            Bin::Add => self.op(op::F64_ADD),
            Bin::Sub => self.op(op::F64_SUB),
            Bin::Mul => self.op(op::F64_MUL),
            Bin::Div => self.op(op::F64_DIV),
            _ => self.call(bin_helper(op)),
        }
    }

    /// Leave the value of `e` on the stack.
    fn value(&mut self, e: &Expr) {
        if Self::is_condition(e) {
            self.condition(e);
            return self.op(op::F64_FROM_I32);
        }
        match e {
            Expr::Num(v) => self.f64(*v),
            Expr::Var(i) => {
                let v = self.var(*i, false);
                self.op1(op::GET, v);
            }
            Expr::Reg(i) => {
                self.op1(op::GET, GLOBALS);
                self.access(op::F64_LOAD, offset_of!(Globals, regs) + i * 8);
            }
            Expr::Mem(s, a) => {
                self.memory(*s);
                self.value(a);
                self.call(Helper(mem_get as *const () as usize, 2));
            }
            Expr::Un(f, x) => {
                self.value(x);
                match f {
                    Un::Neg => self.op(op::F64_NEG),
                    Un::Abs => self.op(op::F64_ABS),
                    Un::Floor => self.op(op::F64_FLOOR),
                    Un::Ceil => self.op(op::F64_CEIL),
                    Un::Int => self.op(op::F64_TRUNC),
                    Un::Sqrt => self.op(op::F64_SQRT),
                    Un::Sqr => {
                        let t = self.local(F64);
                        self.op1(op::TEE, t);
                        self.op1(op::GET, t);
                        self.op(op::F64_MUL);
                    }
                    _ => self.call(un_helper(*f)),
                }
            }
            Expr::Bin(op, a, b) => {
                self.value(a);
                self.value(b);
                self.binary(*op);
            }
            Expr::If(c, t, f) => {
                self.condition(c);
                self.op(op::IF);
                self.op(F64);
                self.value(t);
                self.op(op::ELSE);
                self.value(f);
                self.op(op::END);
            }
            Expr::Block(body) => {
                let Some((last, rest)) = body.split_last() else {
                    return self.f64(0.0);
                };
                for s in rest {
                    self.value(s);
                    self.op(op::DROP);
                }
                self.value(last);
            }
            Expr::Assign(op, target, value) => self.assign(*op, target, value),
            Expr::Loop(count, body) => {
                let (v, n) = (self.local(F64), self.local(I32));
                self.f64(0.0);
                self.op1(op::SET, v);
                self.op1(op::GET, GLOBALS);
                self.value(count);
                self.call(Helper(loop_count as *const () as usize, 5));
                self.op1(op::TEE, n);
                self.op1(op::IF, VOID.into());
                self.op1(op::LOOP, VOID.into());
                self.value(body);
                self.op1(op::SET, v);
                self.op1(op::GET, n);
                self.i32(1);
                self.op(op::I32_SUB);
                self.op1(op::TEE, n);
                self.op1(op::BR_IF, 0);
                self.op(op::END);
                self.op(op::END);
                self.op1(op::GET, v);
            }
            Expr::While(body) => {
                let (v, left) = (self.local(F64), self.local(I32));
                self.i32(MAX_LOOP as i32);
                self.op1(op::SET, left);
                self.op1(op::LOOP, VOID.into());
                self.value(body);
                self.op1(op::SET, v);
                self.op1(op::GET, GLOBALS);
                self.op1(op::GET, v);
                self.call(Helper(go_on as *const () as usize, 5));
                self.op1(op::GET, left);
                self.i32(1);
                self.op(op::I32_SUB);
                self.op1(op::TEE, left);
                self.op(op::I32_EQZ);
                self.op(op::I32_EQZ);
                self.op(op::I32_AND);
                self.op1(op::BR_IF, 0);
                self.op(op::END);
                self.op1(op::GET, v);
            }
            Expr::Memset(a) | Expr::Memcpy(a) => {
                self.op1(op::GET, MEM);
                a.iter().for_each(|x| self.value(x));
                self.op1(op::GET, GLOBALS);
                let f = match e {
                    Expr::Memset(_) => mem_set as *const () as usize,
                    _ => mem_copy as *const () as usize,
                };
                self.call(Helper(f, 7));
            }
            Expr::Free(a) => {
                self.op1(op::GET, MEM);
                self.value(a);
                self.call(Helper(mem_free as *const () as usize, 2));
            }
            Expr::Rand(a) => {
                self.op1(op::GET, GLOBALS);
                self.value(a);
                self.call(Helper(rand as *const () as usize, 2));
            }
            Expr::And(..) | Expr::Or(..) => unreachable!("these are conditions"),
        }
    }

    fn assign(&mut self, op: Option<Bin>, target: &Expr, value: &Expr) {
        if let Expr::Mem(s, a) = target {
            self.memory(*s);
            self.value(a);
            if let Some(op) = op {
                let addr = self.local(F64);
                self.op1(op::TEE, addr);
                self.memory(*s);
                self.op1(op::GET, addr);
                self.call(Helper(mem_get as *const () as usize, 2));
                self.value(value);
                self.binary(op);
            } else {
                self.value(value);
            }
            return self.call(Helper(mem_put as *const () as usize, 3));
        }
        if let Expr::Reg(_) = target {
            self.op1(op::GET, GLOBALS);
        }
        match (op, value) {
            (None, Expr::Num(v)) => self.f64(storable(*v)),
            (None, e) if Self::is_condition(e) => self.value(e),
            _ => {
                if let Some(op) = op {
                    self.value(target);
                    self.value(value);
                    self.binary(op);
                } else {
                    self.value(value);
                }
                self.storable();
            }
        }
        match target {
            Expr::Var(i) => {
                let v = self.var(*i, true);
                self.op1(op::TEE, v);
            }
            Expr::Reg(i) => {
                let t = self.local(F64);
                self.op1(op::TEE, t);
                self.access(op::F64_STORE, offset_of!(Globals, regs) + i * 8);
                self.op1(op::GET, t);
            }
            _ => unreachable!("the parser only builds assignable targets"),
        }
    }

    /// [`storable`], for the number on the stack.
    fn storable(&mut self) {
        let t = self.local(F64);
        self.op1(op::TEE, t);
        self.f64(0.0);
        for (limit, compare) in [(f64::MIN_POSITIVE, op::F64_GE), (f64::INFINITY, op::F64_LT)] {
            self.op1(op::GET, t);
            self.op(op::F64_ABS);
            self.f64(limit);
            self.op(compare);
        }
        self.op(op::I32_AND);
        self.op(op::SELECT);
    }

    /// The finished function, with its size in front.
    fn finish(mut self) -> Vec<u8> {
        let body = std::mem::take(&mut self.code);
        let mut vars: Vec<_> = self.vars.drain().collect();
        vars.sort_unstable();

        number(&mut self.code, self.locals.len() as u32);
        for ty in std::mem::take(&mut self.locals) {
            self.code.extend([1, ty]);
        }
        for (slot, (local, _)) in &vars {
            self.op1(op::GET, VARS);
            self.access(op::F64_LOAD, slot * 8);
            self.op1(op::SET, *local);
        }
        self.code.extend(body);
        for (slot, (local, _)) in vars.iter().filter(|v| v.1 .1) {
            self.op1(op::GET, VARS);
            self.op1(op::GET, *local);
            self.access(op::F64_STORE, slot * 8);
        }
        self.op(op::END);
        let mut out = Vec::new();
        number(&mut out, self.code.len() as u32);
        out.extend(self.code);
        out
    }
}

/// Write a module that exports each program under its position in the list.
fn module(programs: &[&mut Program]) -> (Vec<u8>, Vec<Helper>) {
    let mut helpers = Vec::new();
    let mut code = Vec::new();
    for p in programs {
        let mut w = Writer {
            code: Vec::new(),
            helpers: &mut helpers,
            locals: Vec::new(),
            vars: HashMap::new(),
        };
        w.value(&p.tree);
        code.extend(w.finish());
    }

    let mut out = b"\0asm\x01\0\0\0".to_vec();
    let mut types = Vec::new();
    for (args, result) in TYPES {
        types.push(0x60);
        number(&mut types, args.len() as u32);
        types.extend(args);
        types.extend([1, result]);
    }
    section(&mut out, 1, TYPES.len(), &types);

    let mut imports = Vec::new();
    text(&mut imports, "m");
    text(&mut imports, "memory");
    imports.extend([2, 0, 0]);
    for (i, h) in helpers.iter().enumerate() {
        text(&mut imports, "m");
        text(&mut imports, &i.to_string());
        imports.extend([0, h.1]);
    }
    section(&mut out, 2, helpers.len() + 1, &imports);
    section(&mut out, 3, programs.len(), &vec![ENTRY; programs.len()]);

    let mut exports = Vec::new();
    for i in 0..programs.len() {
        text(&mut exports, &i.to_string());
        exports.push(0);
        number(&mut exports, (helpers.len() + i) as u32);
    }
    section(&mut out, 7, programs.len(), &exports);
    section(&mut out, 10, programs.len(), &code);
    (out, helpers)
}

thread_local! {
    /// Places in the function table that dropped programs have left.
    static FREE: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// A compiled program's place in the function table.
pub struct Machine(u32);

impl Drop for Machine {
    fn drop(&mut self) {
        FREE.with_borrow_mut(|f| f.push(self.0));
    }
}

impl Machine {
    fn add(f: &Function) -> Result<Self, JsValue> {
        let table: WebAssembly::Table = wasm_bindgen::function_table().unchecked_into();
        let i = match FREE.with_borrow_mut(Vec::pop) {
            Some(i) => i,
            None => table.grow(1)?,
        };
        let m = Self(i);
        table.set(i, f)?;
        Ok(m)
    }

    pub fn run(&self, vars: &mut [f64], mem: &mut Memory, g: &mut Globals) -> f64 {
        // SAFETY: `add` put a function of this type at this place in the table,
        // and nothing replaces it until `self` is dropped. It reads and writes
        // only the slots that its `Context` handed out. `Context::run` checks
        // that `vars` has that many. It passes the other two pointers to the helpers above.
        unsafe {
            let f = transmute::<usize, Entry>(self.0 as usize);
            f(vars.as_mut_ptr(), mem, g)
        }
    }
}

/// Compile programs, so that [`Context::run`](super::Context::run) no longer
/// interprets them. If this fails, they still run as before.
pub async fn compile(mut programs: Vec<&mut Program>) -> Result<(), JsValue> {
    if programs.is_empty() {
        return Ok(());
    }
    let (bytes, helpers) = module(&programs);
    let table: WebAssembly::Table = wasm_bindgen::function_table().unchecked_into();
    let ours = Object::new();
    Reflect::set(&ours, &"memory".into(), &wasm_bindgen::memory())?;
    for (i, h) in helpers.iter().enumerate() {
        Reflect::set(&ours, &i.to_string().into(), &table.get(h.0 as u32)?.into())?;
    }
    let imports = Object::new();
    Reflect::set(&imports, &"m".into(), &ours)?;
    let made = JsFuture::from(WebAssembly::instantiate_buffer(&bytes, &imports)).await?;
    let instance = Reflect::get(&made, &"instance".into())?;
    let exports = Reflect::get(&instance, &"exports".into())?;
    for (i, p) in programs.iter_mut().enumerate() {
        let f = Reflect::get(&exports, &i.to_string().into())?;
        p.machine = Some(Machine::add(f.unchecked_ref())?);
    }
    Ok(())
}
