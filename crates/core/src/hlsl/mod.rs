//! Compiles MilkDrop's warp and composite shaders, written in Direct3D 9 HLSL,
//! to WGSL.

mod emit;
mod lex;
mod parse;

use parse::{Function, Ty};

/// The size of the uniform buffer a shader reads, in `f32`s.
pub const UNIFORMS: usize = (2 + 14 + 8 + 4) * 4 + 24 * 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Draws the warp mesh. Entry points take the mesh's position and uv.
    Warp,
    /// Draws the whole screen from three vertices, with no vertex buffer.
    Composite,
}

/// A texture that a shader reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    /// In lower case, without `sampler_` or its filter prefix.
    pub name: String,
    pub volume: bool,
}

impl Texture {
    /// Bindings before this are the uniforms and the four samplers.
    pub const FIRST_BINDING: u32 = 5;
    /// WebGPU guarantees this many per shader.
    pub const MAX: usize = 16;

    /// Whether this is one of the blurred pictures, and which: 1, 2 or 3.
    pub fn blur_level(&self) -> usize {
        ["blur1", "blur2", "blur3"]
            .iter()
            .position(|b| self.name == *b)
            .map_or(0, |i| i + 1)
    }
    fn is_blur(&self) -> bool {
        self.blur_level() > 0
    }
    /// Whether this is drawn each frame, rather than noise or an image.
    fn is_picture(&self) -> bool {
        self.is_blur() || self.name == "main"
    }
}

/// A compiled shader, with entry points `vs` and `fs`.
#[derive(Clone, Debug)]
pub struct Shader {
    pub wgsl: String,
    /// In binding order, from [`Texture::FIRST_BINDING`].
    pub textures: Vec<Texture>,
    /// Whether the shader reads the picture in several places, or blurred. In a
    /// warp shader, such patterns grow from single pixels, so their look
    /// depends on the resolution.
    pub compares_pixels: bool,
    /// Whether it also rounds colours to steps. The patterns can then depend on
    /// lines having jagged edges.
    pub rounds_colours: bool,
}

/// Compile a preset's shader text.
pub fn compile(stage: Stage, source: &str) -> Result<Shader, String> {
    if source.len() > 128_000 {
        return Err("the shader is too long".into());
    }
    let text = lex::strip_comments(source);
    let (head, rest) = text
        .split_once("shader_body")
        .ok_or("shader_body is missing")?;
    let open = rest.find('{').ok_or("shader_body has no {")?;
    // as MilkDrop does, ignore anything after the last bracket
    let close = rest
        .rfind('}')
        .filter(|c| *c > open)
        .ok_or("shader_body is never closed")?;

    let mut pre = lex::Preprocessor::default();
    pre.run(include_str!("include.hlsl"))?;
    pre.run(match stage {
        Stage::Warp => "#define uv_orig _uv.zw",
        Stage::Composite => "#define uv_orig _uv.xy\n#define hue_shader _vDiffuse.xyz",
    })?;
    let lines = |s: &str| "\n".repeat(s.matches('\n').count());
    let globals = parse::Parser::new(pre.run(head)?).module()?;
    let pad = lines(head) + &lines(&rest[..open]);
    let body = format!("{pad}void shader_body() {}", &rest[open..=close]);
    let mut body = parse::Parser::new(pre.run(&body)?).module()?;
    let body = body
        .functions
        .pop()
        .filter(|_| body.functions.is_empty() && body.globals.is_empty());
    let body: Function = body
        .filter(|b| b.ret == Ty::Void)
        .ok_or("shader_body closes too early")?;
    let (wgsl, textures, rounds) = emit::emit(stage, &globals, &body)?;
    let reads = wgsl.matches("picture(t_").count();
    let repeats = reads > 1 || (reads > 0 && wgsl.contains("loop {"));
    let compares_pixels = repeats || textures.iter().any(Texture::is_blur);
    Ok(Shader {
        compares_pixels,
        rounds_colours: compares_pixels && rounds,
        wgsl,
        textures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile a composite shader and have naga check it.
    fn wgsl(source: &str) -> String {
        let s = compile(Stage::Composite, source).unwrap_or_else(|e| panic!("{source}\n{e}"));
        let module = naga::front::wgsl::parse_str(&s.wgsl)
            .unwrap_or_else(|e| panic!("{source}\n{}", e.emit_to_string(&s.wgsl)));
        naga::valid::Validator::new(Default::default(), Default::default())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{source}\n{}", e.emit_to_string(&s.wgsl)));
        s.wgsl
    }
    fn body(code: &str) -> String {
        wgsl(&format!("shader_body {{ {code} }}"))
    }
    fn error(source: &str) -> String {
        compile(Stage::Composite, source).unwrap_err()
    }

    #[test]
    fn hlsl_conversions_become_explicit() {
        for code in [
            "ret = 1;",
            "ret = tex2D(sampler_main, uv);",
            "float4 a = 0; float3 b = a; float2 c = b; ret.xy = c + a;",
            "float x = uv; ret = x * float3(1, 2, 3);",
            "int i = 2.7; ret = i / 4 + (float)i / 4;",
            "bool b = uv.x > 0.5; ret = b * 0.5 + (uv.y > 0.5);",
            "ret = uv.x > 0.5 ? 1 : float3(uv, 0);",
            "float4 a = {1, 2, uv}; ret = a.wzyx;",
            "ret = (float3)uv.x; ret = dot(uv, 1) + length(3) + normalize(uv).x;",
            "if (uv.x) ret = 1; else ret = !uv.y;",
        ] {
            body(code);
        }
    }

    #[test]
    fn shaders_that_compare_pixels_are_recognised() {
        for (code, compares) in [
            (
                "ret = GetPixel(uv) * 0.9 + tex2D(sampler_noise_lq, uv);",
                false,
            ),
            ("ret = 1;", false),
            ("ret = GetPixel(uv) - GetPixel(uv + texsize.zw);", true),
            ("ret = GetBlur1(uv);", true),
            ("int n = 0; while (n++ < 5) ret += GetPixel(uv * n);", true),
        ] {
            let shader = compile(Stage::Warp, &format!("shader_body {{ {code} }}")).unwrap();
            assert_eq!(shader.compares_pixels, compares, "{code}");
            assert!(!shader.rounds_colours, "{code}");
        }
        let steps = "ret = max(GetPixel(uv), GetPixel(uv_orig)); ret = floor(ret * 7) / 7;";
        let shader = compile(Stage::Warp, &format!("shader_body {{ {steps} }}")).unwrap();
        assert!(shader.rounds_colours);
    }

    #[test]
    fn side_effects_inside_expressions_work() {
        for code in [
            "float a, b; a = b = 0.5; ret = a + b++;",
            "ret.zx = uv; ret.xy *= 2; ret.x += ret.y -= 0.1;",
            "int n = 0; while (n++ < 5) ret += 0.1;",
            "for (int i = 0; i < 3; i++) { if (i == 1) continue; ret += 0.1; } ret += i;",
            "int i = 0; do { i += 1; if (i > 5) break; } while (i < 9); ret = i;",
            "uv = uv * 2; uv.x += 1; ret = float3(uv, uv_orig.x);",
            "q1 = 2; time += 1; ret = q1 * time;",
            "float s, c; sincos(ang, s, c); ret = s * c;",
        ] {
            body(code);
        }
    }

    #[test]
    fn matrices_functions_and_arrays_work() {
        for source in [
            "shader_body { float2x2 m = {1, 2, 3, 4}; ret.xy = mul(uv, m) + mul(m, uv) + m[0] + m._m01_21; }",
            "shader_body { ret = mul(float3(uv, 1), rot_d1) + mul(float4(uv, 0, 1), rot_s2); }",
            "shader_body { float2x2 m = float2x2(uv, uv) * 2 - 1; m[1].x = 3; m = mul(m, m); ret.xy = m[0]; }",
            "static float k = 3; const float2 t[2] = {1, 2, 3, 4};\n
             float f(float x) { return x * k; } float3 f(float3 x) { return x; }\n
             void g(inout float a, out float2 b) { a += 1; b = a; }\n
             shader_body { float a = 1; float2 b; g(a, b); for (int i = 0; i < 2; i++) ret += f(a) * f(ret) + b.x * t[i].y; }",
            "sampler sampler_pw_leaf; float4 texsize_leaf;\n
             shader_body { ret = tex2D(sampler_pw_leaf, uv * texsize_leaf.zw) + tex3D(sampler_noisevol_hq, float3(uv, time)); }",
        ] {
            wgsl(source);
        }
    }

    #[test]
    fn literals_that_wgsl_rejects_still_compile() {
        body("ret = 1.0 / 0.0; ret += 1 % 0; ret += pow(0, -1) + log(0) + sqrt(-1) + clamp(uv.x, 1, 0);");
        body("ret = 1e40 + smoothstep(1, 1, 1);");
    }

    #[test]
    fn the_preprocessor_follows_c() {
        let s = wgsl(
            "#define SQ(x) ((x)*(x))\n#define TWICE(x) SQ(x) + \\\n SQ(x)\n#define self self\n\
             #if defined(SQ) && !defined(NOPE)\n#define V 0.25\n#else\n#define V bad bad\n#endif\n\
             shader_body { /* ret = no; */ float self = V; // } \n ret = TWICE(self + 1) + GetPixel(uv); }",
        );
        assert!(s.contains("0.25f") && !s.contains("bad"));
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        assert_eq!(error("ret = 1;"), "shader_body is missing");
        assert_eq!(
            error("shader_body\n{\nret = foo;\n}"),
            "line 3: foo is not defined"
        );
        assert!(error("shader_body {\nfloat3 a = uv; }").contains("cannot turn float2 into float3"));
        assert!(error("shader_body {\nret = (1 + ; }").starts_with("line 2: expected a value"));
    }

    #[test]
    fn hostile_text_is_refused_quickly() {
        let deep = "(".repeat(50_000);
        let long = "1+".repeat(20_000);
        for code in [deep, long, "{".repeat(50_000), "-".repeat(50_000)] {
            error(&format!("shader_body {{ ret = {code}1; }}"));
        }
        let bomb: String = (1..40)
            .map(|i| format!("#define a{i} a{0} a{0}\n", i - 1))
            .collect();
        assert!(error(&format!("{bomb}shader_body {{ ret = a39; }}")).contains("too much"));
    }

    /// These crashed or froze the page. Browsers have less room for recursion
    /// than tests do, so `scripts/check-equations.sh` tries such text there too.
    #[test]
    fn text_that_grows_or_runs_deep_is_refused() {
        let long = [
            "1+".repeat(5_000) + "1",
            "uv.x".to_owned() + &".x".repeat(5_000),
            "(1".to_owned() + &",1".repeat(5_000) + ")",
        ];
        for code in long {
            let e = error(&format!("shader_body {{ ret = {code}; }}"));
            assert!(e.contains("too long"), "{e}");
        }
        // but a long table is not a deep one
        let row = "float2(1+2+3+4+5, 1+2+3+4+5)".to_owned();
        let table = vec![row; 1000].join(", ");
        body(&format!("float2 t[1000] = {{{table}}}; ret.xy = t[7];"));
        let e = error(&format!("shader_body {{ float a{}; }}", "[1]".repeat(40)));
        assert!(e.contains("fewer dimensions"), "{e}");
        // the limit on macros holds for the whole shader, not for each part
        let wide = format!("#define A {}\n", "1 ".repeat(30_000));
        let uses = "A\n#\n".repeat(10);
        let e = error(&format!("{wide}shader_body {{ ret = {uses}; }}"));
        assert!(e.contains("too much"), "{e}");
        // each pair of casts once made the text four times as long
        let casts = "(float)(float4x4)".repeat(12);
        assert!(body(&format!("ret = {casts}(uv.x + 1);")).len() < 20_000);
        // and comments were once searched for again and again
        body(&("//\n".repeat(40_000) + "ret = 1;"));
    }

    #[test]
    fn conditions_in_the_preprocessor_follow_c() {
        for (condition, want) in [
            ("1 + 2 * 3 == 7", true),
            ("(1 + 2) * 3 == 9", true),
            ("7 % 4 - 3", false),
            ("-1 < 0 && 1.5 > 1", true),
            ("0 || !1", false),
            ("4 / 2 >= 3 || 2 <= 1", false),
            ("1 != 1", false),
            ("UNKNOWN", false),
            ("0x10 == 16", true),
            ("defined SIX", true),
            ("defined(SIX) && SIX == 6", true),
            ("!defined(SEVEN)", true),
        ] {
            let s = wgsl(&format!(
                "#define SIX 6\n#if {condition}\n#define V 0.25\n#else\n#define V 0.75\n#endif\n\
                 shader_body {{ ret = V; }}"
            ));
            let found = (s.contains("0.25f"), s.contains("0.75f"));
            assert_eq!(found, (want, !want), "{condition}");
        }
    }

    #[test]
    fn only_the_chosen_branch_is_used() {
        let s = wgsl(
            "#if 0\n#define V bad\n#if 1\n#error bad\n#else\nbad\n#endif\n\
             #elif 1\n#define V 0.25\n#elif 1\n#define V bad\n#else\n#define V bad\n#endif\n\
             #define GONE bad\n#undef GONE\n#ifndef GONE\n#define GONE 0.125\n#endif\n\
             #ifdef NOPE\nbad\n#endif\n#pragma ignored\n\
             shader_body { ret = V + GONE; }",
        );
        assert!(s.contains("0.25f") && s.contains("0.125f") && !s.contains("bad"));
    }

    #[test]
    fn macros_join_words_and_leave_bare_names_alone() {
        let s = wgsl(
            "#define JOIN(a, b) a##b\n#define N(a) a##1\n#define f(x) (x * 0.125)\n\
             shader_body { float ab1 = 0.25; float f = 0.5; ret = N(JOIN(a, b)) + f + f(f); }",
        );
        for n in ["0.25f", "0.5f", "0.125f"] {
            assert!(s.contains(n), "{s}");
        }
    }

    #[test]
    fn numbers_are_read_as_hlsl_writes_them() {
        let s = body("ret = 1.5f + .25h + 0x10 + 3u + 2e-1 + 5.; ret *= 1e2;");
        for n in ["1.5f", "0.25f", "16i", "3i", "0.2f", "5.0f", "100.0f"] {
            assert!(s.contains(n), "{n} in {s}");
        }
    }

    #[test]
    fn mistakes_in_the_preprocessor_are_reported() {
        for (head, want) in [
            ("#endif", "line 1: #endif without #if"),
            ("\n#else", "line 2: #else without #if"),
            ("#elif 1", "line 1: #elif without #if"),
            ("#error too old", "line 1:  too old"),
            ("#define", "line 1: #define needs a name"),
            ("#if", "line 1: cannot work out this #if"),
            ("#if defined 3", "line 1: defined needs a name"),
            ("#if 1 << 2", "line 1: cannot work out this #if"),
            (
                "#define F(a, b) a\nfloat x = F(1);",
                "line 2: F takes 2 arguments, not 1",
            ),
            (
                "#define F(a) a\nfloat x = F(1;",
                "line 2: F( is never closed",
            ),
            (
                "#define J(a) a##+\nfloat x = J(b);",
                "line 2: cannot join with ##",
            ),
            ("float x = 1 @ 2;", "line 1: unexpected character '@'"),
        ] {
            assert_eq!(error(&format!("{head}\nshader_body {{ }}")), want, "{head}");
        }
    }

    #[test]
    fn unusual_declarations_are_accepted() {
        for source in [
            "sampler2D sampler_main = sampler_state { Filter = LINEAR; };\n
             uniform float4 extra : register(c9), other[2];;\n
             float twice(float x : TEXCOORD0) : COLOR0;\n
             float twice(in float x) : COLOR0 { return x * 2; }\n
             void nothing(void) { return; }\n
             half1x3 row;\n
             shader_body { nothing(); ; [unroll(4)] for (;;) { break; } { ret = twice(extra.x) + row; } }",
            "float never(float x) { if (x > 1) return x; }\n shader_body { ret = never(uv.x); }",
            "shader_body { float2 a[2] = {{1, 2}, uv}; ret.xy = a[1]; if (ret.x < 0) discard; }",
        ] {
            wgsl(source);
        }
    }

    #[test]
    fn mistakes_in_the_code_are_reported() {
        for (code, want) in [
            ("ret = nothing(1);", "nothing is not a known function"),
            ("ret = sin(1, 2);", "sin takes 1 arguments, not 2"),
            ("ret = float3(1, 2);", "float3 needs 3 values, not 2"),
            ("ret = uv.q;", "no member .q on a value of size 2"),
            ("ret = uv.xyz;", "no member .xyz on a value of size 2"),
            ("ret.xx = uv;", "a swizzle assigns the same part twice"),
            ("float a; a.xx = uv;", "cannot assign to .xx"),
            ("float a[2]; a[2] = 1;", "index 2 is out of range"),
            ("float a[2] = {1, 2, 3};", "3 values for an array of 2"),
            (
                "float a[0];",
                "expected an array size from 1 to 1024, found 0",
            ),
            ("float a[2]; ret = a.x;", "float[2] has no member x"),
            ("float a[2]; a.x = 1;", "float[2] has no member x"),
            (
                "float a[2]; ret = a + 1;",
                "+ does not work on float[2] and int",
            ),
            ("float a[2]; ret = -a;", "- does not work on float[2]"),
            ("ret = uv.x[0];", "this cannot be indexed"),
            ("1 = 2;", "this cannot be assigned to"),
            ("ret = sin({1, 2});", "a {list} is not allowed here"),
            (
                "float2x2 m = 1; ret = m._m02;",
                "no member ._m02 on a matrix",
            ),
            ("float2x2 m = 1; ret = m.x;", "no member .x on a matrix"),
            ("float2x2 m = 1; m._11_22 = uv;", "only one matrix element"),
            (
                "ret = tex2D(uv, uv);",
                "the first argument must be a sampler",
            ),
            ("ret = tex3D(sampler_main, uv);", "tex3D cannot read main"),
            (
                "ret = texCUBE(sampler_main, uv);",
                "texCUBE is not supported",
            ),
            (
                "ret = tex2D(sampler_main);",
                "tex2D takes 2 arguments, not 1",
            ),
            ("ret = reflect(1.0, 2.0);", "reflect needs vectors"),
            (
                "ret = determinant(uv);",
                "determinant needs a square matrix",
            ),
            (
                "do ret = 1; until (1);",
                "expected \"while\", found \"until\"",
            ),
            ("float a = 1", "expected \";\", found \"}\""),
        ] {
            let e = error(&format!("shader_body {{ {code} }}"));
            assert!(e.starts_with("line 1: ") && e.contains(want), "{code}: {e}");
        }
        assert!(error(&format!("{}shader_body {{}}", " ".repeat(128_000))).contains("too long"));
        assert_eq!(error("shader_body ;"), "shader_body has no {");
        assert_eq!(error("shader_body {"), "shader_body is never closed");
        assert_eq!(
            error("shader_body { } float f() { }"),
            "shader_body closes too early"
        );
    }

    #[test]
    fn a_shader_may_read_only_so_many_textures() {
        let read = |n: usize| {
            let reads = (0..n).map(|i| format!("ret += tex2D(sampler_a{i}, uv).xyz;"));
            format!("shader_body {{ {} }}", reads.collect::<String>())
        };
        wgsl(&read(Texture::MAX));
        assert!(error(&read(Texture::MAX + 1)).contains("more than 16 textures"));
    }
}
