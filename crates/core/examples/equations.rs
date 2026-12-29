//! Plays presets twice, with their equations interpreted and compiled to
//! WebAssembly, and checks that both give exactly the same drawing.
//! `scripts/check-equations.sh` builds and runs this.

#[cfg(target_arch = "wasm32")]
mod check {
    use milkdroxide_core::audio::{test_signal, Analyser};
    use milkdroxide_core::eel::{machine::compile, Context, Globals};
    use milkdroxide_core::engine::{Engine, Frame, DEFAULT_GRID};
    use milkdroxide_core::hlsl::Stage;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = performance)]
        fn now() -> f64;
    }

    /// Every number in a frame that depends on equations, as bits.
    fn bits(f: &Frame) -> impl Iterator<Item = u32> + '_ {
        let lists = [&f.before_warp, &f.after_warp];
        let vertices = lists.into_iter().flat_map(|b| &b.vertices);
        let vertices = vertices.flat_map(|v| {
            let ([x, y], [s, t], [r, g, b, a]) = (v.pos, v.uv, v.rgba);
            [x, y, s, t, r, g, b, a, v.radius]
        });
        let uniforms = f.uniforms.iter().flat_map(|u| u.iter());
        let numbers = f.mesh.iter().flatten().chain(uniforms).copied();
        numbers.chain(vertices).map(f32::to_bits)
    }
    fn same(a: &Frame, b: &Frame) -> bool {
        // the last part is short, and prints numbers exactly
        let rest = |f: &Frame| {
            let draws = (&f.before_warp.draws, &f.after_warp.draws);
            format!("{draws:?}{:?}{:?}", f.composite, f.blur)
        };
        bits(a).eq(bits(b)) && rest(a) == rest(b)
    }

    /// Code that uses every operator and function, given `x` and `y`.
    const SNIPPETS: &str = "
        x + y; x - y; x * y; x / y; x % y; x ^ y; x | y; x & y; -x; !x
        x == y; x != y; x < y; x > y; x <= y; x >= y; x && y; x || y
        a = x; a += y; a -= x; a *= y; a /= x; a %= y; a ^= x; a |= y; a &= x
        sin(x); cos(x); tan(x); asin(x); acos(x); atan(x); sqrt(x); sqr(x)
        exp(x); log(x); log10(x); abs(x); floor(x); ceil(x); sign(x)
        invsqrt(x); int(x); bnot(x); atan2(x, y); pow(x, y); min(x, y)
        max(x, y); sigmoid(x, y); band(x, y); bor(x, y); above(x, y)
        below(x, y); equal(x, y); if(x, y, 7); x ? y : 7; (x < y) + 1
        a = x < y; a = b = x; a = 1/0; reg05 = x; reg05 += y; reg99 = !x
        megabuf(x) = y; megabuf(3) = y; megabuf(3) += x; megabuf(3) + x
        gmegabuf(5) = x; gmegabuf(5) *= y; gmegabuf(5); 3[1] = x; x[y]
        memset(x, y, 9); memset(2, x, 9); megabuf(7); memcpy(4, 1, x)
        memcpy(x, y, 6); megabuf(5); freembuf(x); megabuf(7); rand(x)
        loop(x, a += y); loop(3, loop(2, a += x)); loop(3, b = loop(a -= 1, y))
        n = 5; while(n -= 1); while(a = rand(9)); while(exec2(a += 1, x))
        exec3(a = x, b = y, a - b); a = 5; a += (a = x; 2); reg05 += (reg05 = y)
        megabuf(a = 3) += (a = 4; megabuf(3) = x); if(x, a = 1, b = 2); a - b
        0 && (a = 9); 1 || (b = 9); x && (a = 3); y || (b = 4); a / b
        memset(0, x, 100); loop(30, memset(0, y, 9000)); megabuf(1)
        loop(30, memcpy(0, x, 9000)); megabuf(1)
        loop(1000000, loop(1000000, n += 1)); n; while(1)";

    /// Compare every snippet for awkward inputs. Returns the first that differs.
    #[wasm_bindgen]
    pub async fn snippets() -> Result<Option<String>, JsValue> {
        let (nan, inf) = (f64::NAN, f64::INFINITY);
        let inputs = [
            0.0, -0.0, 1.0, -1.0, 0.5, 2.5, -3.7, 6.0, 9e-6, 1e-310, 1e20, -1e300, inf, -inf, nan,
        ];
        let codes: Vec<_> = SNIPPETS.split([';', '\n']).map(str::trim).collect();
        // brackets may hold a semicolon, so join pieces until they balance
        let mut whole: Vec<String> = Vec::new();
        let mut open = 0;
        for code in codes.into_iter().filter(|c| !c.is_empty()) {
            match whole.last_mut().filter(|_| open > 0) {
                Some(last) => *last += &format!("; {code}"),
                None => whole.push(code.into()),
            }
            open += code.matches('(').count() as i32 - code.matches(')').count() as i32;
        }

        let mut both = [0, 1].map(|_| {
            let mut c = Context::default();
            c.slots(["x", "y", "a", "b", "n"]);
            let programs: Vec<_> = whole.iter().map(|s| c.compile(s).expect(s)).collect();
            (c, programs, Globals::new(1))
        });
        compile(both[1].1.iter_mut().collect()).await?;
        for x in inputs {
            for y in inputs {
                for (c, _, g) in &mut both {
                    c.set("x", x);
                    c.set("y", y);
                    g.loop_budget = 5_000;
                }
                for (i, code) in whole.iter().enumerate() {
                    let [a, b] = both.each_mut().map(|(c, programs, g)| {
                        let v = c.run(&programs[i], g);
                        let all = [v].into_iter().chain(c.vars.clone()).chain(g.regs);
                        // equations cannot tell one NaN from another
                        let all = all.map(|v| if v.is_nan() { 1 } else { v.to_bits() });
                        (all.collect::<Vec<_>>(), g.loop_budget)
                    });
                    if a != b {
                        return Ok(Some(format!("{code} with x = {x}, y = {y}")));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Load presets that once crashed the page. A crash here ends the program.
    #[wasm_bindgen]
    pub fn hostile() {
        // just under the limits and far over them
        for n in [1_900, 60_000] {
            for code in [
                "1+".repeat(n) + "1",
                "uv.x".to_owned() + &".x".repeat(n),
                "1".to_owned() + &",1".repeat(n),
                "(float)(float4x4)".repeat(n.min(5_000)) + "uv.x",
            ] {
                for code in [format!("ret = {code};"), format!("{code};")] {
                    let text = format!("shader_body {{ {code} }}");
                    let _ = milkdroxide_core::hlsl::compile(Stage::Composite, &text);
                }
            }
        }
        let dimensions = format!("shader_body {{ float a{}; }}", "[1]".repeat(40_000));
        let macros = format!(
            "#define A {}\n{}shader_body {{ }}",
            "1 ".repeat(60_000),
            "A\n#\n".repeat(900)
        );
        for text in [dimensions, macros] {
            assert!(milkdroxide_core::hlsl::compile(Stage::Composite, &text).is_err());
        }
        let mut c = Context::default();
        let p = c.compile("loop(1000000, memset(0, 1, 8388608))").unwrap();
        c.run(&p, &mut Globals::new(1));
    }

    /// Returns the milliseconds per frame interpreted and compiled, how long
    /// compiling took, and the first frame that differs, or -1.
    #[wasm_bindgen]
    pub async fn play(text: &str, frames: u32) -> Result<Vec<f64>, JsValue> {
        let new = || Engine::new(text, 1920, 1080, DEFAULT_GRID, 1);
        let mut both = [new(), new()];
        let start = now();
        both[1].compile_equations().await?;
        let compiling = now() - start;
        let mut sound = Analyser::default();
        let mut took = [0.0; 2];
        for i in 0..frames {
            let s = sound.update(test_signal(i as f64 / 60.0), 60.0);
            for (e, took) in both.iter_mut().zip(&mut took) {
                let start = now();
                e.advance(&s, 1.0 / 60.0, 60.0);
                // leave out the frames before the compiled code is optimised
                if i >= frames / 2 {
                    *took += now() - start;
                }
            }
            if !same(&both[0].frame, &both[1].frame) {
                return Ok(vec![0.0, 0.0, 0.0, i as f64]);
            }
        }
        let n = (frames - frames / 2) as f64;
        Ok(vec![took[0] / n, took[1] / n, compiling, -1.0])
    }
}

fn main() {}
