//! A probe, not a test (ignored): how the sandbox handles loops, built-ins, memory and recursion. Run with
//! `ONLY=loop,oom STACK=1048576 TICKOPS=10000000 cargo test -j 2 --release --test sandbox_probe -- --ignored --nocapture`.
use battlebench::api::*;
use battlebench::map::generate;
use battlebench::rules::Rules;
use battlebench::sandbox::{Limits, Script};

fn game() -> Game {
    let r = Rules::BB1;
    let map = generate(&r, 3);
    Game { rules: r, map: map.clone(), side: "west", me_start: map.starts[0], enemy_start: map.starts[1], round: 1, score: [0, 0], seed: 12345 }
}
fn view(t: u32) -> View {
    View { tick: t, me: MeView { x: 3500, y: 4500, hull: 0, speed: 0, turret: 0, armour: 100, reload: 0 }, enemy: None, shells: vec![], zone: [0, 0, 40000, 24000], ops: 0, last: vec![] }
}

#[test]
#[ignore]
fn explore() {
    let cases = [
        ("loop", "function tick(){ while(true){} }"),
        ("repeat", "function tick(){ 'x'.repeat(1<<24); return {} }"),
        ("fill", "let a = new Uint8Array(30e6); function tick(){ a.fill(1); return {} }"),
        ("tsort", "let a = new Float64Array(2e6); for (let i=0;i<a.length;i++) a[i]=(i*7919)%1000; function tick(){ a.sort(); return {} }"),
        ("join", "let a = new Array(1e6).fill('ab'); function tick(){ a.join(','); return {} }"),
        ("recurse", "let d=0; function f(n){ d++; return n ? 1 + f(n-1) : 0 } function tick(){ d=0; try { f(1e7) } catch(e) { console.log(String(e), d) } return {} }"),
        ("recurse2", "let d=0; function f(n, a, b, c){ d++; let x=[a,b,c]; return n ? 1 + f(n-1, x, b, c) : 0 } function tick(){ d=0; try { f(1e7,1,2,3) } catch(e) { console.log(String(e), d) } return {} }"),
        ("rmap", "let d=0; function f(n){ d++; return n ? [1].map(() => f(n-1))[0] : 0 } function tick(){ d=0; try { f(1e7) } catch(e) { console.log(String(e), d) } return {} }"),
        ("rsort", "let d=0; function f(n){ d++; if (n) [2,1].sort((a,b) => (f(n-1), a-b)); return 0 } function tick(){ d=0; try { f(1e7) } catch(e) { console.log(String(e), d) } return {} }"),
        ("rget", "let d=0; const o={ get x(){ d++; return this.x } }; function tick(){ d=0; try { o.x } catch(e) { console.log(String(e), d) } return {} }"),
        ("rstr", "let d=0; const o={ toString(){ d++; return 'a' + this } }; function tick(){ d=0; try { String(o) } catch(e) { console.log(String(e), d) } return {} }"),
        ("rreplacer", "let d=0; function f(n){ d++; return JSON.stringify({a:1}, () => f(n-1)) } function tick(){ d=0; try { f(1e7) } catch(e) { console.log(String(e), d) } return {} }"),
        ("rproxy", "let d=0; const p = new Proxy({}, { get(t,k){ d++; return p[k] } }); function tick(){ d=0; try { p.x } catch(e) { console.log(String(e), d) } return {} }"),
        ("rregexp", "function tick(){ try { /(a*)*b/.test('a'.repeat(40)) } catch(e) { console.log(String(e)) } return {} }"),
        ("oom2", "let k=[]; function tick(){ for(;;) k.push(new Array(1e6).fill(1.5)) }"),
        ("oom3", "let k=[]; function tick(){ try { for(;;) k.push(new Float64Array(1e6)) } catch(e) { console.log(String(e), k.length); k=[] } return {} }"),
        ("oom4", "let k=[]; function tick(){ try { for(;;) k.push('x'.repeat(1e6) + k.length) } catch(e) { console.log(String(e), k.length); k=[] } return {} }"),
        ("count1k", "let s=0; function tick(){ for (let i=0;i<1000;i++) s+=i; return {} }"),
        ("count10k", "let s=0; function tick(){ for (let i=0;i<10000;i++) s+=i; return {} }"),
        ("empty", "function tick(){ return {} }"),
        ("hard1", "function tick(){ 'x'.repeat(1 << 24); return {} }"),
        ("hard2", "function tick(){ 'xy'.repeat(1 << 24); return {} }"),
        ("hard3", "function tick(){ new Array(1 << 21).fill(1).join(','); return {} }"),
        ("hard4", "function tick(){ new Float64Array(1 << 22).reverse().reverse().reverse(); return {} }"),
        ("rjson", "let o={}; let p=o; for (let i=0;i<1e5;i++){ p.a={}; p=p.a } function tick(){ try { JSON.stringify(o) } catch(e) { console.log(String(e)) } return {} }"),
        ("oom", "let k=[]; function tick(){ try { for(;;) k.push(new Array(1e6).fill(1.5)) } catch(e) { console.log(String(e)); k=[] } return {} }"),
        ("bigstr", "let s='x'; function tick(){ try { for(;;) s = s + s } catch(e) { console.log(String(e)); s='x' } return {} }"),
    ];
    let only = std::env::var("ONLY").unwrap_or_default();
    let stack: u32 = std::env::var("STACK").ok().and_then(|v| v.parse().ok()).unwrap_or(1 << 20);
    for (name, src) in cases {
        if !only.is_empty() && !only.split(',').any(|o| o == name) { continue }
        let big: u64 = std::env::var("TICKOPS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000_000);
        let lim = Limits { js_stack: stack, tick_ops: big, ..Limits::BB1 };
        let mut s = Script::new(name, src.as_bytes(), lim);
        let t0 = std::time::Instant::now();
        let r0 = s.setup(&game());
        let ts = t0.elapsed();
        for t in 0..2 {
            let t0 = std::time::Instant::now();
            let r = s.tick(&view(t));
            println!("{name:8} setup {:?} {:?} | tick {t}: {:?} ops {} in {:?} err {:?} log {:?}", r0.outcome, ts, r.outcome, r.ops, t0.elapsed(), r.error.as_deref().map(|e| e.lines().next().unwrap_or("")), r.log);
        }
    }
}
