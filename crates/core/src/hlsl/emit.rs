//! Turns parsed HLSL into WGSL.
//!
//! WGSL has no implicit conversions, no side effects inside expressions and no
//! assignment to swizzles such as `a.xy`. So every value here carries its type,
//! and side effects are written out as statements before the one that uses them.
//! That keeps HLSL's meaning, because it evaluates both sides of `&&` and `?:`.
//!
//! An HLSL matrix row becomes a WGSL matrix column. `m[i]` then means the same
//! in both, and `mul(a, b)` becomes `b * a`.

use super::parse::{Base, Expr, Function, Module, Stmt, StmtKind, Ty, Var, FLOAT};
use super::{Stage, Texture};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;

type Result<T> = std::result::Result<T, String>;

/// Direct3D 9 hardware stopped at 255. This is for loops that never end.
const MAX_LOOPS: u32 = 1024;

const ROTATIONS: [&str; 6] = ["s", "d", "f", "vf", "uf", "rand"];

fn vec(n: u8) -> Ty {
    Ty::Vec(Base::Float, n)
}

/// A WGSL expression and its type.
#[derive(Clone, Debug)]
struct Val {
    s: String,
    ty: Ty,
}

/// Something that can be assigned to: a WGSL reference and any swizzle of it.
struct Place {
    base: String,
    ty: Ty,
    swizzle: Option<Vec<u8>>,
}

impl Place {
    fn read(&self) -> Val {
        match (&self.swizzle, &self.ty) {
            (Some(sw), Ty::Vec(b, _)) => Val {
                s: format!("{}.{}", self.base, letters(sw)),
                ty: Ty::Vec(*b, sw.len() as u8),
            },
            _ => Val {
                s: self.base.clone(),
                ty: self.ty.clone(),
            },
        }
    }
}

fn letters(sw: &[u8]) -> String {
    sw.iter().map(|i| b"xyzw"[*i as usize] as char).collect()
}

fn wgsl(ty: &Ty) -> Result<String> {
    Ok(match ty {
        Ty::Vec(b, 1) => ["bool", "i32", "f32"][*b as usize].into(),
        Ty::Vec(b, n) => format!("vec{n}{}", ["<bool>", "i", "f"][*b as usize]),
        Ty::Mat(r, c) => format!("mat{r}x{c}f"),
        Ty::Array(t, n) => format!("array<{}, {n}>", wgsl(t)?),
        Ty::Void | Ty::Sampler => return Err("this type cannot hold a value".into()),
    })
}

fn show(ty: &Ty) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Sampler => "sampler".into(),
        Ty::Vec(b, n) => {
            let b = ["bool", "int", "float"][*b as usize];
            if *n == 1 {
                b.into()
            } else {
                format!("{b}{n}")
            }
        }
        Ty::Mat(r, c) => format!("float{r}x{c}"),
        Ty::Array(t, n) => format!("{}[{n}]", show(t)),
    }
}

fn float(v: f64) -> String {
    let v = (v as f32).clamp(f32::MIN, f32::MAX);
    if v < 0.0 {
        format!("({v:?}f)")
    } else {
        format!("{v:?}f")
    }
}

/// The type both sides of an operator convert to: the shorter vector, and the
/// wider kind of number.
fn common(a: &Ty, b: &Ty) -> Option<Ty> {
    Some(match (a, b) {
        (Ty::Vec(x, n), Ty::Vec(y, m)) => {
            let n = if *n == 1 || *m == 1 {
                *n.max(m)
            } else {
                *n.min(m)
            };
            Ty::Vec(*x.max(y), n)
        }
        (Ty::Mat(r, c), Ty::Mat(r2, c2)) => Ty::Mat(*r.min(r2), *c.min(c2)),
        (Ty::Mat(..), Ty::Vec(_, 1)) => a.clone(),
        (Ty::Vec(_, 1), Ty::Mat(..)) => b.clone(),
        _ => return None,
    })
}

struct Sig {
    name: String,
    ret: Ty,
    params: Vec<(Ty, bool, bool)>,
}

struct Emitter {
    scopes: Vec<HashMap<Rc<str>, (String, Ty)>>,
    functions: HashMap<Rc<str>, Vec<Sig>>,
    samplers: HashSet<Rc<str>>,
    /// MilkDrop's constants that the shader assigns to. It gets copies of them.
    written: Vec<Rc<str>>,
    textures: Vec<Texture>,
    rounds_colours: bool,
    out: String,
    names: u32,
    depth: u32,
    line: u32,
    ret: Ty,
}

/// The WGSL, the textures it reads, and whether it rounds colours.
pub type Emitted = (String, Vec<Texture>, bool);

pub fn emit(stage: Stage, module: &Module, body: &Function) -> Result<Emitted> {
    let mut written = Vec::new();
    let e = loop {
        let known = written.len();
        let mut e = Emitter {
            scopes: vec![HashMap::new()],
            functions: HashMap::new(),
            samplers: HashSet::new(),
            written,
            textures: Vec::new(),
            rounds_colours: false,
            out: String::new(),
            names: 0,
            depth: 0,
            line: 0,
            ret: Ty::Void,
        };
        let result = e.module(module, body);
        match result {
            Ok(()) => break e,
            // found another constant that needs a copy, so start again with it
            Err(_) if e.written.len() > known => written = e.written,
            Err(m) if m.starts_with("line ") => return Err(m),
            Err(m) => return Err(format!("line {}: {m}", e.line)),
        }
    };
    let mut s = String::from(include_str!("prelude.wgsl"));
    s.push_str(match stage {
        Stage::Warp => include_str!("warp.wgsl"),
        Stage::Composite => include_str!("composite.wgsl"),
    });
    for (i, t) in e.textures.iter().enumerate() {
        let dim = if t.volume { "3d" } else { "2d" };
        let binding = Texture::FIRST_BINDING + i as u32;
        writeln!(
            s,
            "@group(0) @binding({binding}) var t_{}: texture_{dim}<f32>;",
            t.name
        )
        .unwrap();
    }
    s.push_str(&e.out);
    Ok((s, e.textures, e.rounds_colours))
}

impl Emitter {
    fn module(&mut self, m: &Module, body: &Function) -> Result<()> {
        // globals become private variables, set up before the body runs
        let mut declared = String::new();
        self.out.push_str("fn init_globals() {\n");
        for name in self.written.clone() {
            let v = self.builtin(&name).ok_or("not a constant")?;
            let var = self.declare(&name, &v.ty);
            writeln!(declared, "var<private> {var}: {};", wgsl(&v.ty)?).unwrap();
            self.put(&format!("{var} = {};", v.s));
        }
        for (line, v) in &m.globals {
            self.line = *line;
            if v.ty == Ty::Sampler {
                self.samplers.insert(v.name.clone());
                continue;
            }
            if self.builtin(&v.name).is_some() {
                continue;
            }
            let init = v
                .init
                .as_ref()
                .map(|i| self.initial(i, &v.ty))
                .transpose()?;
            let name = self.declare(&v.name, &v.ty);
            writeln!(declared, "var<private> {name}: {};", wgsl(&v.ty)?).unwrap();
            if let Some(init) = init {
                self.put(&format!("{name} = {init};"));
            }
        }
        self.out.push_str("}\n");
        self.out.push_str(&declared);

        for (i, f) in m.functions.iter().enumerate() {
            let sig = Sig {
                name: format!("f{i}_{}", f.name),
                ret: f.ret.clone(),
                params: f
                    .params
                    .iter()
                    .map(|p| (p.ty.clone(), p.input, p.output))
                    .collect(),
            };
            self.functions.entry(f.name.clone()).or_default().push(sig);
        }
        for (i, f) in m.functions.iter().enumerate() {
            self.function(f, &format!("f{i}_{}", f.name))?;
        }
        self.scopes.push(HashMap::new());
        for (name, n) in [("_uv", 4), ("_rad_ang", 2), ("_vDiffuse", 4), ("ret", 3)] {
            let var = format!("in{}{name}", if name == "ret" { "_" } else { "" });
            self.scopes[1].insert(name.into(), (var, vec(n)));
        }
        self.function(body, "shader_body")
    }

    fn function(&mut self, f: &Function, name: &str) -> Result<()> {
        self.line = f.line;
        self.ret = f.ret.clone();
        self.scopes.push(HashMap::new());
        let mut head = Vec::new();
        let mut copies = String::new();
        for (i, p) in f.params.iter().enumerate() {
            let ty = wgsl(&p.ty)?;
            let var = self.declare(&p.name, &p.ty);
            if p.output {
                head.push(format!("p{i}: ptr<function, {ty}>"));
                // read and write the caller's variable directly
                self.scopes
                    .last_mut()
                    .unwrap()
                    .insert(p.name.clone(), (format!("(*p{i})"), p.ty.clone()));
            } else {
                head.push(format!("p{i}: {ty}"));
                writeln!(copies, "var {var} = p{i};").unwrap();
            }
        }
        let ret = match &f.ret {
            Ty::Void => String::new(),
            t => format!(" -> {}", wgsl(t)?),
        };
        write!(self.out, "fn {name}({}){ret} {{\n{copies}", head.join(", ")).unwrap();
        self.statements(&f.body)?;
        let returns = matches!(
            f.body.last(),
            Some(Stmt {
                kind: StmtKind::Return(_),
                ..
            })
        );
        if f.ret != Ty::Void && !returns {
            let line = format!("return {}();", wgsl(&f.ret)?);
            self.put(&line);
        }
        self.out.push_str("}\n");
        self.scopes.pop();
        Ok(())
    }

    fn put(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
    }
    fn fresh(&mut self, stem: &str) -> String {
        self.names += 1;
        format!("{stem}_{}", self.names)
    }
    /// Every variable gets its own WGSL name, so scopes can never clash.
    fn declare(&mut self, name: &Rc<str>, ty: &Ty) -> String {
        let var = self.fresh(&format!("v_{name}"));
        let scope = self.scopes.last_mut().unwrap();
        scope.insert(name.clone(), (var.clone(), ty.clone()));
        var
    }
    /// Give a value a name, unless it is already cheap to repeat.
    fn atom(&mut self, v: Val) -> Val {
        if v.s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.".contains(c))
        {
            return v;
        }
        let name = self.fresh("t");
        // wgpu rejects some constant matrices once they are indexed, so a
        // matrix goes in a variable, which it does not treat as constant
        let kind = if matches!(v.ty, Ty::Mat(..)) {
            "var"
        } else {
            "let"
        };
        self.put(&format!("{kind} {name} = {};", v.s));
        Val { s: name, ty: v.ty }
    }

    /// The same for WGSL whose type is known.
    fn named(&mut self, s: String, ty: &Ty) -> String {
        self.atom(Val { s, ty: ty.clone() }).s
    }

    fn statements(&mut self, body: &[Stmt]) -> Result<()> {
        for s in body {
            self.statement(s)?;
            // WGSL rejects code that can never run
            use StmtKind::*;
            if matches!(s.kind, Return(_) | Break | Continue | Discard) {
                break;
            }
        }
        Ok(())
    }
    fn scoped(&mut self, s: &Stmt) -> Result<()> {
        self.scopes.push(HashMap::new());
        let r = match &s.kind {
            StmtKind::Block(b) => self.statements(b),
            _ => self.statement(s),
        };
        self.scopes.pop();
        r
    }

    fn statement(&mut self, s: &Stmt) -> Result<()> {
        self.line = s.line;
        match &s.kind {
            StmtKind::Declare(vars) => {
                for v in vars {
                    self.variable(v)?;
                }
            }
            StmtKind::Expr(e) => {
                self.effect(e)?;
            }
            StmtKind::Block(_) => {
                self.put("{");
                self.scoped(s)?;
                self.put("}");
            }
            StmtKind::If(cond, then, other) => {
                let c = self.condition(cond)?;
                self.put(&format!("if {c} {{"));
                self.scoped(then)?;
                if let Some(o) = other {
                    self.put("} else {");
                    self.scoped(o)?;
                }
                self.put("}");
            }
            StmtKind::Loop {
                init,
                cond,
                step,
                body,
                test_last,
            } => {
                // the counter stays visible after the loop, as old HLSL allowed
                if let Some(i) = init {
                    self.statement(i)?;
                }
                let n = self.fresh("n");
                self.put(&format!(
                    "var {n} = 0u;\nloop {{\nif {n} >= {MAX_LOOPS}u {{ break; }}"
                ));
                if let (Some(c), false) = (cond, test_last) {
                    let c = self.condition(c)?;
                    self.put(&format!("if !{c} {{ break; }}"));
                }
                self.scoped(body)?;
                self.put(&format!("continuing {{\n{n} += 1u;"));
                if let Some(e) = step {
                    self.effect(e)?;
                }
                if let (Some(c), true) = (cond, test_last) {
                    let c = self.condition(c)?;
                    self.put(&format!("break if !{c};"));
                }
                self.put("}\n}");
            }
            StmtKind::Return(None) => self.put("return;"),
            StmtKind::Return(Some(e)) => {
                let ty = self.ret.clone();
                let v = self.value(e, &ty)?;
                self.put(&format!("return {v};"));
            }
            StmtKind::Break => self.put("break;"),
            StmtKind::Continue => self.put("continue;"),
            StmtKind::Discard => self.put("discard;"),
        }
        Ok(())
    }

    fn variable(&mut self, v: &Var) -> Result<()> {
        if v.ty == Ty::Sampler {
            self.samplers.insert(v.name.clone());
            return Ok(());
        }
        let ty = wgsl(&v.ty)?;
        // work out the value first: `float x = x;` means the outer x
        let init = v
            .init
            .as_ref()
            .map(|i| self.initial(i, &v.ty))
            .transpose()?;
        let name = self.declare(&v.name, &v.ty);
        match init {
            Some(i) => self.put(&format!("var {name}: {ty} = {i};")),
            None => self.put(&format!("var {name}: {ty};")),
        }
        Ok(())
    }

    /// The value of an initialiser, which may be a `{list}`.
    fn initial(&mut self, e: &Expr, ty: &Ty) -> Result<String> {
        match (e, ty) {
            (Expr::List(items), Ty::Array(t, n)) => {
                // the brackets round each element are optional
                let per = items.len() / *n as usize;
                let flat = !items.iter().any(|i| matches!(i, Expr::List(_)));
                if flat && per > 1 && items.len() == per * *n as usize {
                    let items: Result<Vec<_>> =
                        items.chunks(per).map(|i| Ok(self.make(t, i)?.s)).collect();
                    return Ok(format!("{}({})", wgsl(ty)?, items?.join(", ")));
                }
                if items.len() != *n as usize {
                    return Err(format!("{} values for an array of {n}", items.len()));
                }
                let items: Result<Vec<_>> = items.iter().map(|i| self.initial(i, t)).collect();
                Ok(format!("{}({})", wgsl(ty)?, items?.join(", ")))
            }
            (Expr::List(items), _) => Ok(self.make(ty, items)?.s),
            _ => self.value(e, ty),
        }
    }

    /// Run an expression for its side effects alone.
    fn effect(&mut self, e: &Expr) -> Result<()> {
        if let Expr::Comma(a, b) = e {
            self.effect(a)?;
            return self.effect(b);
        }
        let v = self.expr(e)?;
        if v.ty == Ty::Void {
            if !v.s.is_empty() {
                self.put(&format!("{};", v.s));
            }
        } else if matches!(e, Expr::Call(..)) && v.s.contains('(') {
            self.put(&format!("_ = {};", v.s));
        }
        Ok(())
    }

    fn condition(&mut self, e: &Expr) -> Result<String> {
        let v = self.value(e, &Ty::Vec(Base::Bool, 1))?;
        Ok(if v.starts_with('(') {
            v
        } else {
            format!("({v})")
        })
    }
    fn value(&mut self, e: &Expr, ty: &Ty) -> Result<String> {
        if let Expr::List(items) = e {
            return Ok(self.make(ty, items)?.s);
        }
        let v = self.expr(e)?;
        self.convert(v, ty)
    }

    fn convert(&mut self, v: Val, to: &Ty) -> Result<String> {
        if v.ty == *to {
            return Ok(v.s);
        }
        let fail = Err(format!("cannot turn {} into {}", show(&v.ty), show(to)));
        match (&v.ty, to) {
            (Ty::Vec(b, n), Ty::Vec(b2, n2)) => {
                if n < n2 && *n != 1 {
                    return fail;
                }
                let mut s = v.s;
                if n > n2 {
                    let _ = write!(s, ".{}", &"xyzw"[..*n2 as usize]);
                }
                if n < n2 && b != b2 {
                    s = format!("{}({s})", wgsl(&Ty::Vec(*b2, 1))?);
                }
                if n < n2 || b != b2 {
                    s = format!("{}({s})", wgsl(to)?);
                }
                Ok(s)
            }
            (Ty::Vec(_, 1), Ty::Mat(r, c)) => {
                let s = self.convert(v, &FLOAT)?;
                // without a name, casts back and forth would double it each time
                let s = self.named(s, &FLOAT);
                let row = format!("vec{c}f({s})");
                Ok(format!(
                    "{}({})",
                    wgsl(to)?,
                    vec![row; *r as usize].join(", ")
                ))
            }
            (Ty::Mat(r, c), Ty::Mat(r2, c2)) if r >= r2 && c >= c2 => {
                let (r2, c2) = (*r2, *c2 as usize);
                let m = self.atom(v).s;
                let rows: Vec<_> = (0..r2)
                    .map(|i| format!("{m}[{i}].{}", &"xyzw"[..c2]))
                    .collect();
                Ok(format!("{}({})", wgsl(to)?, rows.join(", ")))
            }
            (Ty::Mat(..), Ty::Vec(_, 1)) => {
                let s = format!("{}[0].x", v.s);
                self.convert(Val { s, ty: FLOAT }, to)
            }
            (Ty::Mat(2, 2), Ty::Vec(_, 4)) => {
                let m = self.atom(v).s;
                self.convert(
                    Val {
                        s: format!("vec4f({m}[0], {m}[1])"),
                        ty: vec(4),
                    },
                    to,
                )
            }
            (Ty::Vec(_, 4), Ty::Mat(2, 2)) => {
                let s = self.convert(v, &vec(4))?;
                let a = self.named(s, &vec(4));
                Ok(format!("mat2x2f({a}.xy, {a}.zw)"))
            }
            _ => fail,
        }
    }

    /// Constants and textures that MilkDrop provides, by their HLSL names.
    fn builtin(&mut self, name: &str) -> Option<Val> {
        let val = |s: String, ty| Some(Val { s, ty });
        if name == "rand_frame" || name == "rand_preset" {
            return val(format!("u.{name}"), vec(4));
        }
        if let Some(i) = name.strip_prefix("_c").and_then(|n| n.parse::<u8>().ok()) {
            return (i < 14).then(|| Val {
                s: format!("u.c[{i}]"),
                ty: vec(4),
            });
        }
        if let (Some(q), 3) = (name.strip_prefix("_q"), name.len()) {
            let i = q.as_bytes()[0].wrapping_sub(b'a');
            return (i < 8).then(|| Val {
                s: format!("u.q[{i}]"),
                ty: vec(4),
            });
        }
        if let Some(r) = name.strip_prefix("rot_") {
            let (kind, n) = r.split_at(r.len().checked_sub(1)?);
            let k = ROTATIONS.iter().position(|k| *k == kind)?;
            let n = n.parse::<usize>().ok().filter(|n| (1..=4).contains(n))?;
            return val(format!("u.rot[{}]", k * 4 + n - 1), Ty::Mat(4, 3));
        }
        if let Some(t) = name.strip_prefix("texsize_") {
            let t = self.texture(t).ok()?;
            let size = format!("textureDimensions(t_{})", t.name);
            let size = if t.volume { size + ".xy" } else { size };
            return val(format!("size_of({size})"), vec(4));
        }
        None
    }

    fn texture(&mut self, name: &str) -> Result<Texture> {
        let name = name.to_ascii_lowercase();
        if let Some(t) = self.textures.iter().find(|t| t.name == name) {
            return Ok(t.clone());
        }
        if self.textures.len() == Texture::MAX {
            return Err(format!("more than {} textures", Texture::MAX));
        }
        let volume = name.starts_with("noisevol_");
        self.textures.push(Texture { name, volume });
        Ok(self.textures[self.textures.len() - 1].clone())
    }

    /// The texture and sampler that a name such as `sampler_fc_main` means.
    fn sampler(&mut self, e: Option<&Expr>) -> Result<(Texture, &'static str)> {
        let name = match e {
            Some(Expr::Var(n)) if n.starts_with("sampler_") || self.samplers.contains(n) => n,
            _ => return Err("the first argument must be a sampler".into()),
        };
        let full = name.strip_prefix("sampler_").unwrap_or(name);
        let prefix = full.get(..3).unwrap_or("").to_ascii_lowercase();
        let mode = match &*prefix {
            "fw_" | "wf_" => Some("linear_wrap"),
            "fc_" | "cf_" => Some("linear_clamp"),
            "pw_" | "wp_" => Some("nearest_wrap"),
            "pc_" | "cp_" => Some("nearest_clamp"),
            _ => None,
        };
        let t = self.texture(if mode.is_some() { &full[3..] } else { full })?;
        let default = if t.is_blur() {
            "linear_clamp"
        } else {
            "linear_wrap"
        };
        Ok((t, mode.unwrap_or(default)))
    }

    fn place(&mut self, e: &Expr) -> Result<Place> {
        match e {
            Expr::Var(name) => match self.scopes.iter().rev().find_map(|s| s.get(name)) {
                Some((base, ty)) => Ok(Place {
                    base: base.clone(),
                    ty: ty.clone(),
                    swizzle: None,
                }),
                None => {
                    if self.builtin(name).is_some() {
                        self.written.push(name.clone());
                    }
                    Err(format!("{name} cannot be assigned to"))
                }
            },
            Expr::Index(b, i) => {
                let p = self.place(b)?;
                let (None, Some(ty)) = (&p.swizzle, element(&p.ty)) else {
                    return Err("this cannot be indexed".into());
                };
                let base = self.index(&p.base, i, &p.ty)?;
                Ok(Place {
                    base,
                    ty,
                    swizzle: None,
                })
            }
            Expr::Member(b, m) => {
                let mut p = self.place(b)?;
                if let Ty::Mat(r, c) = p.ty {
                    let [(i, j)] = matrix_member(m, r, c)?[..] else {
                        return Err("only one matrix element can be assigned at a time".into());
                    };
                    let base = format!("{}[{i}].{}", p.base, letters(&[j]));
                    return Ok(Place {
                        base,
                        ty: FLOAT,
                        swizzle: None,
                    });
                }
                let Ty::Vec(_, n) = p.read().ty else {
                    return Err(format!("{} has no member {m}", show(&p.ty)));
                };
                let sw = swizzle(m, n)?;
                if n == 1 && p.swizzle.is_none() {
                    return if sw.len() == 1 {
                        Ok(p)
                    } else {
                        Err(format!("cannot assign to .{m}"))
                    };
                }
                p.swizzle = Some(match p.swizzle {
                    Some(old) => sw.iter().map(|i| old[*i as usize]).collect(),
                    None => sw,
                });
                Ok(p)
            }
            _ => Err("this cannot be assigned to".into()),
        }
    }

    fn index(&mut self, base: &str, i: &Expr, ty: &Ty) -> Result<String> {
        let len = match ty {
            Ty::Vec(_, n) | Ty::Mat(n, _) => *n as u32,
            Ty::Array(_, n) => *n,
            _ => 0,
        };
        if let Expr::Int(k) = i {
            if *k < 0 || *k >= len as i64 {
                return Err(format!("index {k} is out of range"));
            }
            return Ok(format!("{base}[{k}]"));
        }
        let i = self.value(i, &Ty::Vec(Base::Int, 1))?;
        Ok(format!("{base}[clamp({i}, 0, {})]", len as i64 - 1))
    }

    fn assign(&mut self, p: &Place, v: Val) -> Result<Val> {
        let target = p.read();
        let s = self.convert(v, &target.ty)?;
        match &p.swizzle {
            Some(sw) if sw.len() > 1 => {
                if (1..sw.len()).any(|i| sw[..i].contains(&sw[i])) {
                    return Err("a swizzle assigns the same part twice".into());
                }
                let t = self.fresh("t");
                self.put(&format!("let {t} = {s};"));
                for (to, from) in sw.iter().zip(0..) {
                    self.put(&format!(
                        "{}.{} = {t}.{};",
                        p.base,
                        letters(&[*to]),
                        letters(&[from])
                    ));
                }
            }
            _ => self.put(&format!("{} = {s};", target.s)),
        }
        Ok(target)
    }

    fn expr(&mut self, e: &Expr) -> Result<Val> {
        self.depth += 1;
        if self.depth > 200 {
            return Err("the expression is too long".into());
        }
        let r = self.expr_inner(e);
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self, e: &Expr) -> Result<Val> {
        let val = |s: String, ty| Ok(Val { s, ty });
        match e {
            Expr::Float(f) => val(float(*f), FLOAT),
            Expr::Int(i) => match i32::try_from(*i) {
                Ok(i) => val(format!("{i}i"), Ty::Vec(Base::Int, 1)),
                Err(_) => val(float(*i as f64), FLOAT),
            },
            Expr::Bool(b) => val(b.to_string(), Ty::Vec(Base::Bool, 1)),
            Expr::Var(name) => {
                if let Some((s, ty)) = self.scopes.iter().rev().find_map(|s| s.get(name)) {
                    return val(s.clone(), ty.clone());
                }
                self.builtin(name)
                    .ok_or_else(|| format!("{name} is not defined"))
            }
            Expr::Unary(op, a) => {
                let a = self.expr(a)?;
                let ty = match (&a.ty, *op) {
                    (Ty::Vec(_, n), "!") => Ty::Vec(Base::Bool, *n),
                    (Ty::Vec(_, n), "~") => Ty::Vec(Base::Int, *n),
                    (Ty::Vec(b, n), _) => Ty::Vec(*b.max(&Base::Int), *n),
                    (Ty::Mat(..), "-") => a.ty.clone(),
                    (t, _) => return Err(format!("{op} does not work on {}", show(t))),
                };
                if let Ty::Mat(..) = ty {
                    return val(format!("(-1.0f * {})", a.s), ty);
                }
                val(format!("({op}{})", self.convert(a, &ty)?), ty)
            }
            Expr::Binary(op, a, b) => {
                let (a, b) = (self.expr(a)?, self.expr(b)?);
                self.binary(op, a, b)
            }
            Expr::Cond(parts) => {
                let [c, a, b] = &**parts;
                let (c, a, b) = (self.expr(c)?, self.expr(a)?, self.expr(b)?);
                let mut ty = common(&a.ty, &b.ty).ok_or("the two sides of ?: do not match")?;
                let n = match (&c.ty, &ty) {
                    (Ty::Vec(_, n), Ty::Vec(base, 1)) if *n > 1 => {
                        ty = Ty::Vec(*base, *n);
                        *n
                    }
                    (Ty::Vec(_, n), Ty::Vec(_, m)) if *n > 1 => *m,
                    _ => 1,
                };
                let c = self.convert(c, &Ty::Vec(Base::Bool, n))?;
                let (a, b) = (self.convert(a, &ty)?, self.convert(b, &ty)?);
                if let Ty::Mat(r, _) = ty {
                    let c = self
                        .atom(Val {
                            s: c,
                            ty: Ty::Vec(Base::Bool, 1),
                        })
                        .s;
                    let a = self
                        .atom(Val {
                            s: a,
                            ty: ty.clone(),
                        })
                        .s;
                    let b = self
                        .atom(Val {
                            s: b,
                            ty: ty.clone(),
                        })
                        .s;
                    let rows: Vec<_> = (0..r)
                        .map(|i| format!("select({b}[{i}], {a}[{i}], {c})"))
                        .collect();
                    return val(format!("{}({})", wgsl(&ty)?, rows.join(", ")), ty);
                }
                val(format!("select({b}, {a}, {c})"), ty)
            }
            Expr::Assign(op, to, from) => {
                let v = match &**from {
                    Expr::List(items) => {
                        let ty = self.place(to)?.read().ty;
                        self.make(&ty, items)?
                    }
                    from => self.expr(from)?,
                };
                let p = self.place(to)?;
                let v = if op.is_empty() {
                    v
                } else {
                    self.binary(op, p.read(), v)?
                };
                self.assign(&p, v)
            }
            Expr::Step(op, before, a) => {
                let p = self.place(a)?;
                let old = p.read();
                let ty = old.ty.clone();
                let kept = self.fresh("t");
                if !before {
                    self.put(&format!("let {kept} = {};", old.s));
                }
                let one = Val {
                    s: "1i".into(),
                    ty: Ty::Vec(Base::Int, 1),
                };
                let new = self.binary(&op[..1], old, one)?;
                let new = self.assign(&p, new)?;
                if *before {
                    Ok(new)
                } else {
                    val(kept, ty)
                }
            }
            Expr::Comma(a, b) => {
                self.effect(a)?;
                self.expr(b)
            }
            Expr::Cast(ty, a) => {
                let v = self.expr(a)?;
                val(self.convert(v, ty)?, ty.clone())
            }
            Expr::Make(ty, args) => self.make(ty, args),
            Expr::List(_) => Err("a {list} is not allowed here".into()),
            Expr::Index(b, i) => {
                let mut b = self.expr(b)?;
                let ty = element(&b.ty).ok_or("this cannot be indexed")?;
                if let Ty::Mat(..) = b.ty {
                    b = self.atom(b);
                }
                val(self.index(&b.s, i, &b.ty)?, ty)
            }
            Expr::Member(b, m) => {
                let b = self.expr(b)?;
                match b.ty {
                    Ty::Vec(base, 1) => {
                        let n = swizzle(m, 1)?.len() as u8;
                        let s = if n == 1 {
                            b.s
                        } else {
                            format!("{}({})", wgsl(&Ty::Vec(base, n))?, b.s)
                        };
                        val(s, Ty::Vec(base, n))
                    }
                    Ty::Vec(base, n) => {
                        let sw = swizzle(m, n)?;
                        val(
                            format!("{}.{}", b.s, letters(&sw)),
                            Ty::Vec(base, sw.len() as u8),
                        )
                    }
                    Ty::Mat(r, c) => {
                        let parts = matrix_member(m, r, c)?;
                        let a = self.atom(b).s;
                        let s: Vec<_> = parts
                            .iter()
                            .map(|(i, j)| format!("{a}[{i}].{}", letters(&[*j])))
                            .collect();
                        let ty = vec(s.len() as u8);
                        val(
                            if s.len() == 1 {
                                s[0].clone()
                            } else {
                                format!("{}({})", wgsl(&ty)?, s.join(", "))
                            },
                            ty,
                        )
                    }
                    t => Err(format!("{} has no member {m}", show(&t))),
                }
            }
            Expr::Call(name, args) => self.call(name, args),
        }
    }

    fn binary(&mut self, op: &str, a: Val, b: Val) -> Result<Val> {
        let ty = common(&a.ty, &b.ty)
            .ok_or_else(|| format!("{op} does not work on {} and {}", show(&a.ty), show(&b.ty)))?;
        let (base, n) = match ty {
            Ty::Vec(b, n) => (b, n),
            Ty::Mat(r, _) => {
                if !matches!(op, "+" | "-" | "*" | "/") {
                    return Err(format!("{op} does not work on a matrix"));
                }
                // HLSL's operators work on one element at a time, unlike WGSL's *
                let (a, b) = (self.convert(a, &ty)?, self.convert(b, &ty)?);
                let a = self
                    .atom(Val {
                        s: a,
                        ty: ty.clone(),
                    })
                    .s;
                let b = self
                    .atom(Val {
                        s: b,
                        ty: ty.clone(),
                    })
                    .s;
                let rows: Vec<_> = (0..r).map(|i| format!("{a}[{i}] {op} {b}[{i}]")).collect();
                return Ok(Val {
                    s: format!("{}({})", wgsl(&ty)?, rows.join(", ")),
                    ty,
                });
            }
            _ => return Err(format!("{op} does not work on {}", show(&ty))),
        };
        let bools = Ty::Vec(Base::Bool, n);
        let (work, result, op) = match op {
            "&&" => (bools.clone(), bools, "&"),
            "||" => (bools.clone(), bools, "|"),
            "==" | "!=" | "<" | ">" | "<=" | ">=" => (Ty::Vec(base.max(Base::Int), n), bools, op),
            "&" | "|" | "^" | "<<" | ">>" => {
                let ints = Ty::Vec(Base::Int, n);
                (ints.clone(), ints, op)
            }
            _ => {
                let t = Ty::Vec(base.max(Base::Int), n);
                (t.clone(), t, op)
            }
        };
        let (a, mut b) = (self.convert(a, &work)?, self.convert(b, &work)?);
        if op == "<<" || op == ">>" {
            b = format!(
                "{}({b} & {})",
                if n == 1 {
                    "u32".into()
                } else {
                    format!("vec{n}u")
                },
                self.convert(
                    Val {
                        s: "31i".into(),
                        ty: Ty::Vec(Base::Int, 1)
                    },
                    &work
                )?
            );
        }
        // dividing by a literal zero would stop the shader compiling
        if matches!(op, "/" | "%") && (b.contains("0.0f") || b.contains("0i")) {
            b = self.runtime(b, &work)?;
        }
        Ok(Val {
            s: format!("({a} {op} {b})"),
            ty: result,
        })
    }

    /// Hide a constant from WGSL, which works constants out while compiling and
    /// rejects those that overflow.
    fn runtime(&mut self, s: String, ty: &Ty) -> Result<String> {
        let name = self.fresh("k");
        self.put(&format!("var {name}: {} = {s};", wgsl(ty)?));
        Ok(name)
    }

    /// `float3(a, b)` and the like, from parts that add up to the right size.
    fn make(&mut self, ty: &Ty, args: &[Expr]) -> Result<Val> {
        let vals: Vec<Val> = args.iter().map(|a| self.expr(a)).collect::<Result<_>>()?;
        if let [one] = &vals[..] {
            let s = self.convert(one.clone(), ty)?;
            return Ok(Val { s, ty: ty.clone() });
        }
        let size = |t: &Ty| match t {
            Ty::Vec(_, n) => *n as usize,
            Ty::Mat(r, c) => (r * c) as usize,
            _ => 0,
        };
        let (want, got) = (size(ty), vals.iter().map(|v| size(&v.ty)).sum::<usize>());
        if want == 0 || got != want {
            return Err(format!("{} needs {want} values, not {got}", show(ty)));
        }
        let base = match ty {
            Ty::Vec(b, _) => *b,
            _ => Base::Float,
        };
        let mut parts = Vec::new();
        for v in vals {
            match v.ty {
                Ty::Vec(_, n) => {
                    let part = Ty::Vec(base, n);
                    let s = self.convert(v, &part)?;
                    if let (Ty::Mat(..), 2..) = (ty, n) {
                        let a = self.atom(Val { s, ty: part }).s;
                        parts.extend((0..n).map(|i| format!("{a}.{}", letters(&[i]))));
                    } else {
                        parts.push(s);
                    }
                }
                Ty::Mat(r, c) => {
                    let a = self.atom(v).s;
                    parts.extend(
                        (0..r * c).map(|i| format!("{a}[{}].{}", i / c, letters(&[i % c]))),
                    );
                }
                _ => unreachable!("has no size"),
            }
        }
        Ok(Val {
            s: format!("{}({})", wgsl(ty)?, parts.join(", ")),
            ty: ty.clone(),
        })
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> Result<Val> {
        if self.functions.contains_key(name) {
            return self.call_user(name, args);
        }
        if name.starts_with("tex") {
            return self.sample(name, args);
        }
        let need = |n: usize| {
            if args.len() == n {
                Ok(())
            } else {
                Err(format!("{name} takes {n} arguments, not {}", args.len()))
            }
        };
        if name == "sincos" {
            need(3)?;
            let x = self.expr(&args[0])?;
            let x = self.as_float(x)?;
            let x = self.atom(x);
            for (f, to) in ["sin", "cos"].iter().zip(&args[1..]) {
                let p = self.place(to)?;
                self.assign(
                    &p,
                    Val {
                        s: format!("{f}({})", x.s),
                        ty: x.ty.clone(),
                    },
                )?;
            }
            return Ok(Val {
                s: String::new(),
                ty: Ty::Void,
            });
        }
        let mut v: Vec<Val> = args.iter().map(|a| self.expr(a)).collect::<Result<_>>()?;
        let ok = |s: String, ty: Ty| Ok(Val { s, ty });

        // one argument, worked on part by part
        let same = match name {
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "exp"
            | "exp2" | "floor" | "ceil" | "round" | "trunc" | "degrees" | "radians"
            | "saturate" => Some((name, false)),
            "frac" => Some(("fract", false)),
            "ddx" => Some(("dpdx", false)),
            "ddy" => Some(("dpdy", false)),
            // Direct3D 9 instructions ignore the sign here instead of failing
            "sqrt" => Some(("sqrt", true)),
            "rsqrt" => Some(("inverseSqrt", true)),
            "log" => Some(("log", true)),
            "log2" => Some(("log2", true)),
            _ => None,
        };
        if let Some((f, positive)) = same {
            need(1)?;
            let mut x = self.as_float(v.remove(0))?;
            // positions have two parts, so anything longer is likely a colour
            self.rounds_colours |= matches!(f, "floor" | "ceil" | "round" | "trunc" | "fract")
                && matches!(x.ty, Ty::Vec(_, 3..));
            if positive {
                x.s = self.runtime(format!("abs({})", x.s), &x.ty)?;
            }
            return ok(format!("{f}({})", x.s), x.ty);
        }
        match name {
            "abs" | "sign" => {
                need(1)?;
                let x = v.remove(0);
                let x = if matches!(x.ty, Ty::Vec(Base::Int, _)) {
                    x
                } else {
                    self.as_float(x)?
                };
                ok(format!("{name}({})", x.s), x.ty)
            }
            "log10" => {
                need(1)?;
                let x = self.as_float(v.remove(0))?;
                let a = self.runtime(format!("abs({})", x.s), &x.ty)?;
                ok(format!("(log2({a}) * 0.30103f)"), x.ty)
            }
            "any" | "all" => {
                need(1)?;
                let x = v.remove(0);
                let Ty::Vec(_, n) = x.ty else {
                    return Err(format!("{name} needs a vector"));
                };
                let s = self.convert(x, &Ty::Vec(Base::Bool, n))?;
                ok(format!("{name}({s})"), Ty::Vec(Base::Bool, 1))
            }
            "clip" => {
                need(1)?;
                let x = self.as_float(v.remove(0))?;
                self.put(&format!(
                    "if any({} < {}(0.0f)) {{ discard; }}",
                    x.s,
                    wgsl(&x.ty)?
                ));
                ok(String::new(), Ty::Void)
            }
            "min" | "max" | "pow" | "fmod" | "atan2" | "step" | "lerp" | "clamp" | "smoothstep"
            | "mad" => {
                need(if matches!(name, "lerp" | "clamp" | "smoothstep" | "mad") {
                    3
                } else {
                    2
                })?;
                let mut ty = v[0].ty.clone();
                for x in &v[1..] {
                    ty = common(&ty, &x.ty).ok_or_else(|| format!("{name}: types do not match"))?;
                }
                let Ty::Vec(base, n) = ty else {
                    return Err(format!("{name} does not work on {}", show(&ty)));
                };
                let ints = matches!(name, "min" | "max" | "clamp") && base != Base::Float;
                let ty = Ty::Vec(if ints { Base::Int } else { Base::Float }, n);
                let a: Vec<String> = v
                    .into_iter()
                    .map(|x| self.convert(x, &ty))
                    .collect::<Result<_>>()?;
                let s = match name {
                    // both limits may be literals, in the wrong order
                    "clamp" => format!("min(max({}, {}), {})", a[0], a[1], a[2]),
                    "lerp" => format!("mix({}, {}, {})", a[0], a[1], a[2]),
                    "mad" => format!("({} * {} + {})", a[0], a[1], a[2]),
                    "smoothstep" => {
                        let t = self.runtime(format!("{} - {}", a[1], a[0]), &ty)?;
                        let t = format!("saturate(({} - {}) / {t})", a[2], a[0]);
                        let t = self
                            .atom(Val {
                                s: t,
                                ty: ty.clone(),
                            })
                            .s;
                        format!("({t} * {t} * (3.0f - 2.0f * {t}))")
                    }
                    "fmod" => {
                        let b = self.runtime(a[1].clone(), &ty)?;
                        format!("({} % {b})", a[0])
                    }
                    "pow" => {
                        let x = self.runtime(format!("abs({})", a[0]), &ty)?;
                        format!("pow({x}, {})", a[1])
                    }
                    _ => format!("{name}({}, {})", a[0], a[1]),
                };
                ok(s, ty)
            }
            "length" | "normalize" => {
                need(1)?;
                let x = self.as_float(v.remove(0))?;
                let Ty::Vec(_, n) = x.ty else {
                    return Err(format!("{name} needs a vector"));
                };
                match (name, n) {
                    ("length", _) => ok(format!("length({})", x.s), FLOAT),
                    (_, 1) => ok(format!("sign({})", x.s), FLOAT),
                    _ => ok(format!("normalize{n}({})", x.s), x.ty),
                }
            }
            "dot" | "distance" | "reflect" | "cross" => {
                need(2)?;
                let ty = match common(&v[0].ty, &v[1].ty) {
                    _ if name == "cross" => vec(3),
                    Some(Ty::Vec(_, n)) => vec(n),
                    _ => return Err(format!("{name} needs vectors")),
                };
                let b = self.convert(v.remove(1), &ty)?;
                let a = self.convert(v.remove(0), &ty)?;
                match (name, ty == FLOAT) {
                    ("dot", true) => ok(format!("({a} * {b})"), FLOAT),
                    ("dot" | "distance", _) => ok(format!("{name}({a}, {b})"), FLOAT),
                    ("reflect", true) => Err("reflect needs vectors".into()),
                    _ => ok(format!("{name}({a}, {b})"), ty),
                }
            }
            "refract" | "faceforward" => {
                need(3)?;
                let n = match common(&v[0].ty, &v[1].ty) {
                    Some(Ty::Vec(_, n)) if n > 1 => n,
                    _ => return Err(format!("{name} needs vectors")),
                };
                let last = if name == "refract" { FLOAT } else { vec(n) };
                let c = self.convert(v.remove(2), &last)?;
                let b = self.convert(v.remove(1), &vec(n))?;
                let a = self.convert(v.remove(0), &vec(n))?;
                let f = if name == "refract" {
                    "refract"
                } else {
                    "faceForward"
                };
                ok(format!("{f}({a}, {b}, {c})"), vec(n))
            }
            "transpose" | "determinant" => {
                need(1)?;
                let x = v.remove(0);
                match (name, &x.ty) {
                    ("transpose", Ty::Mat(r, c)) => {
                        ok(format!("transpose({})", x.s), Ty::Mat(*c, *r))
                    }
                    ("determinant", Ty::Mat(r, c)) if r == c => {
                        ok(format!("determinant({})", x.s), FLOAT)
                    }
                    _ => Err(format!("{name} needs a square matrix")),
                }
            }
            "mul" => {
                need(2)?;
                let b = v.remove(1);
                self.mul(v.remove(0), b)
            }
            _ => Err(format!("{name} is not a known function")),
        }
    }

    fn as_float(&mut self, v: Val) -> Result<Val> {
        let Ty::Vec(_, n) = v.ty else {
            return Err(format!("this function does not work on {}", show(&v.ty)));
        };
        Ok(Val {
            s: self.convert(v, &vec(n))?,
            ty: vec(n),
        })
    }

    /// Row vectors go on the left in HLSL. If sizes differ, the larger shrinks.
    fn mul(&mut self, a: Val, b: Val) -> Result<Val> {
        let (ta, tb, ty) = match (&a.ty, &b.ty) {
            (Ty::Vec(_, 1), _) | (_, Ty::Vec(_, 1)) => return self.binary("*", a, b),
            (Ty::Vec(_, n), Ty::Vec(_, m)) => {
                let t = vec(*n.min(m));
                let (a, b) = (self.convert(a, &t)?, self.convert(b, &t)?);
                return Ok(Val {
                    s: format!("dot({a}, {b})"),
                    ty: FLOAT,
                });
            }
            (Ty::Vec(_, n), Ty::Mat(r, c)) => {
                let k = *n.min(r);
                (vec(k), Ty::Mat(k, *c), vec(*c))
            }
            (Ty::Mat(r, c), Ty::Vec(_, n)) => {
                let k = *n.min(c);
                (Ty::Mat(*r, k), vec(k), vec(*r))
            }
            (Ty::Mat(r, c), Ty::Mat(r2, c2)) => {
                let k = *c.min(r2);
                (Ty::Mat(*r, k), Ty::Mat(k, *c2), Ty::Mat(*r, *c2))
            }
            _ => {
                return Err(format!(
                    "mul does not work on {} and {}",
                    show(&a.ty),
                    show(&b.ty)
                ))
            }
        };
        let (a, b) = (self.convert(a, &ta)?, self.convert(b, &tb)?);
        Ok(Val {
            s: format!("({b} * {a})"),
            ty,
        })
    }

    fn sample(&mut self, name: &str, args: &[Expr]) -> Result<Val> {
        let (t, sampler) = self.sampler(args.first())?;
        let lower = name.to_ascii_lowercase();
        let dims = if lower.starts_with("tex3d") { 3 } else { 2 };
        if !(lower.starts_with("tex2d") || dims == 3) {
            return Err(format!("{name} is not supported"));
        }
        if t.volume != (dims == 3) {
            return Err(format!("{name} cannot read {}", t.name));
        }
        let kind = &lower[5..];
        let want = if kind == "grad" { 4 } else { 2 };
        if args.len() != want && !(kind.is_empty() && args.len() == 4) {
            return Err(format!("{name} takes {want} arguments, not {}", args.len()));
        }
        let at = self.expr(&args[1])?;
        let (uv, extra) = if matches!(kind, "lod" | "bias" | "proj") {
            let s = self.convert(at, &vec(4))?;
            let p = self.atom(Val { s, ty: vec(4) }).s;
            (format!("{p}.{}", &"xyz"[..dims]), format!("{p}.w"))
        } else {
            (self.convert(at, &vec(dims as u8))?, String::new())
        };
        let uv = if kind == "proj" {
            format!("({uv} / {extra})")
        } else {
            uv
        };
        let tex = format!("t_{}", t.name);
        let s = if t.is_picture() {
            // no smaller copies exist, so there is no need to choose between them
            format!("picture({tex}, {sampler}, {uv})")
        } else if t.volume {
            format!("textureSampleLevel({tex}, {sampler}, {uv}, 0.0)")
        } else {
            match kind {
                "lod" => format!("textureSampleLevel({tex}, {sampler}, {uv}, {extra})"),
                "bias" => format!("textureSampleBias({tex}, {sampler}, {uv}, {extra})"),
                _ if args.len() == 4 => {
                    let x = self.value(&args[2], &vec(2))?;
                    let y = self.value(&args[3], &vec(2))?;
                    format!("textureSampleGrad({tex}, {sampler}, {uv}, {x}, {y})")
                }
                _ => format!("textureSample({tex}, {sampler}, {uv})"),
            }
        };
        Ok(Val { s, ty: vec(4) })
    }

    fn call_user(&mut self, name: &str, args: &[Expr]) -> Result<Val> {
        let vals: Vec<Val> = args.iter().map(|a| self.expr(a)).collect::<Result<_>>()?;
        // among overloads, take the one that needs the fewest conversions
        let cost = |s: &&Sig| {
            s.params
                .iter()
                .zip(&vals)
                .filter(|((t, ..), v)| *t != v.ty)
                .count()
        };
        let sig = self.functions[name]
            .iter()
            .filter(|s| s.params.len() == args.len())
            .min_by_key(cost)
            .ok_or_else(|| format!("{name} does not take {} arguments", args.len()))?;
        let (wname, ret, params) = (sig.name.clone(), sig.ret.clone(), sig.params.clone());
        let mut list = Vec::new();
        let mut outs = Vec::new();
        for (((ty, input, output), v), e) in params.iter().zip(vals).zip(args) {
            if !output {
                list.push(self.convert(v, ty)?);
                continue;
            }
            let tmp = self.fresh("o");
            let start = if *input {
                format!(" = {}", self.convert(v, ty)?)
            } else {
                String::new()
            };
            self.put(&format!("var {tmp}: {}{start};", wgsl(ty)?));
            list.push(format!("&{tmp}"));
            outs.push((
                e,
                Val {
                    s: tmp,
                    ty: ty.clone(),
                },
            ));
        }
        let mut result = Val {
            s: format!("{wname}({})", list.join(", ")),
            ty: ret,
        };
        // user functions may change globals, so run them now, in order
        if result.ty == Ty::Void {
            self.put(&format!("{};", result.s));
            result.s.clear();
        } else {
            let t = self.fresh("t");
            self.put(&format!("let {t} = {};", result.s));
            result.s = t;
        }
        for (e, v) in outs {
            let p = self.place(e)?;
            self.assign(&p, v)?;
        }
        Ok(result)
    }
}

fn element(ty: &Ty) -> Option<Ty> {
    match ty {
        Ty::Vec(b, 2..) => Some(Ty::Vec(*b, 1)),
        Ty::Mat(_, c) => Some(vec(*c)),
        Ty::Array(t, _) => Some((**t).clone()),
        _ => None,
    }
}

fn swizzle(m: &str, n: u8) -> Result<Vec<u8>> {
    let parts: Option<Vec<u8>> = ["xyzw", "rgba"]
        .iter()
        .find_map(|set| m.chars().map(|c| set.find(c).map(|i| i as u8)).collect());
    parts
        .filter(|p| p.len() <= 4 && p.iter().all(|i| *i < n))
        .ok_or_else(|| format!("no member .{m} on a value of size {n}"))
}

/// `_m01` counts from 0, `_12` from 1.
fn matrix_member(m: &str, rows: u8, cols: u8) -> Result<Vec<(u8, u8)>> {
    let bad = || format!("no member .{m} on a matrix");
    let mut parts = Vec::new();
    for p in m.strip_prefix('_').ok_or_else(bad)?.split('_') {
        let (digits, from) = match p.strip_prefix('m') {
            Some(d) => (d.as_bytes(), b'0'),
            None => (p.as_bytes(), b'1'),
        };
        let [r, c] = digits else { return Err(bad()) };
        let (r, c) = (r.wrapping_sub(from), c.wrapping_sub(from));
        if r >= rows || c >= cols {
            return Err(bad());
        }
        parts.push((r, c));
    }
    if parts.len() > 4 {
        return Err(bad());
    }
    Ok(parts)
}
