//! The script sandbox of design 2.4-2.6: a `tank.js` in QuickJS-ng, compiled to WebAssembly (sandbox/quickjs.wasm,
//! built by sandbox/build.sh from sandbox/guest.c), run by Wasmtime with fuel. Ops = fuel = about one Wasm instruction.
//!
//! - One VM (one Wasm instance) per tank per round. `setup` runs once; a hard stop or a broken VM throws the VM away,
//!   and the next tick starts a new one and runs `setup` again. 100 restarts in a round make a dead script.
//! - Soft stop: the guest's QuickJS interrupt handler asks for the fuel left and stops the script with an error it can't
//!   catch once it has used its budget. Hard stop: Wasmtime runs out of fuel at 1.5 x the budget (a built-in that never
//!   polls the handler). Both are counted in fuel, so they fall on the same instruction on every machine.
//! - Nothing reads a real clock or real randomness: the guest's few WASI calls are answered here with the game clock
//!   (tick x 50 ms) and fixed values; `Math.random` is xoshiro256** seeded from `game.seed`.
//! - The API's numbers are floats; the engine's are integers. Positions and drive are x1000 and headings x10, rounded
//!   half away from zero. Bad orders are dropped with a warning (`Reply.warnings`); the rest of the orders apply.

use std::sync::{mpsc, OnceLock};

use wasmtime::{Caller, Config, Engine, Extern, Instance, Linker, Memory, Module, OptLevel, ResourceLimiter, Store, TypedFunc, Val};

use crate::api::*;
use crate::fmt::{deci, json_str, milli};

/// The guest, built by sandbox/build.sh. Its SHA-256 is in sandbox.md.
pub static WASM: &[u8] = include_bytes!("../sandbox/quickjs.wasm");

/// The limits of design 2.5, in ops (fuel) and bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub tick_ops: u64,
    pub setup_ops: u64, // the script's top level and `setup` together
    pub hard_num: u64,  // the hard stop is at budget x hard_num / hard_den
    pub hard_den: u64,
    pub memory: u64,    // the Wasm linear memory cap; QuickJS's own heap limit (64 MiB) is in guest.c
    pub js_stack: u32,  // bytes of the guest's C stack QuickJS may use before a RangeError
    pub restarts: u32,  // this many restarts in a round make a dead script
    pub source_bytes: usize,
}

impl Limits {
    pub const BB1: Limits = Limits {
        // Calibrated in step 2 (sandbox.md): one full-arena path search costs about 47 M ops (about 4 ms here), so
        // the design's draft of 10 M didn't buy one. 100 M buys two, with room for the rest of a tick.
        tick_ops: 100_000_000,
        setup_ops: 2_000_000_000,
        hard_num: 3,
        hard_den: 2,
        memory: 80 << 20,
        js_stack: 1 << 20,
        restarts: 100,
        source_bytes: 256 << 10,
    };
    fn hard(&self, budget: u64) -> u64 {
        budget * self.hard_num / self.hard_den
    }

    /// The limits as summary.json carries them (with the guest's hash), so a record says what sandbox it played in.
    pub fn to_json(&self) -> String {
        format!(
            "{{\"tick_ops\":{},\"setup_ops\":{},\"hard_stop\":\"{}/{}\",\"js_heap_bytes\":{},\"wasm_memory_bytes\":{},\"js_stack_bytes\":{},\"restarts\":{},\"source_bytes\":{},\"guest_sha256\":\"{}\"}}",
            self.tick_ops,
            self.setup_ops,
            self.hard_num,
            self.hard_den,
            JS_HEAP,
            self.memory,
            self.js_stack,
            self.restarts,
            self.source_bytes,
            guest_sha256()
        )
    }
}

/// QuickJS's own heap limit (`MEM_LIMIT` in sandbox/guest.c; it is built into the guest, not set from here).
pub const JS_HEAP: u64 = 64 << 20;

/// The SHA-256 of the guest (sandbox/quickjs.wasm), as sandbox.md lists it.
pub fn guest_sha256() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| {
        use sha2::{Digest, Sha256};
        Sha256::digest(WASM).iter().map(|b| format!("{b:02x}")).collect()
    })
}

/// Fuel for the host's own work in the guest (parsing the view): not the script's, not counted, and far above need.
const INPUT_FUEL: u64 = 50_000_000;
const LOG_BYTES: usize = 64 * 1024;
const WARNINGS_KEPT: u32 = 200;
const FULL_ERRORS_KEPT: u32 = 50;
const MARK_TEXT_CHARS: usize = 40;
const BUF_SIZE: usize = 1024 * 1024;
const OUT_SIZE: usize = 64 * 1024;
const WASM_STACK: usize = 8 << 20;
const THREAD_STACK: usize = 16 << 20;

/// The one Wasmtime engine and the compiled guest, made once per process.
pub fn engine_and_module() -> &'static (Engine, Module) {
    static EM: OnceLock<(Engine, Module)> = OnceLock::new();
    EM.get_or_init(|| {
        let mut c = Config::new();
        c.consume_fuel(true);
        c.cranelift_opt_level(OptLevel::Speed);
        // Determinism: one bit pattern for every NaN, no relaxed SIMD, no threads. Bulk memory is refused so that
        // copying bytes costs fuel per byte (sandbox/build.sh builds with -mcpu=mvp).
        c.cranelift_nan_canonicalization(true);
        c.wasm_simd(false);
        c.wasm_relaxed_simd(false);
        c.wasm_bulk_memory(false);
        c.wasm_multi_memory(false);
        // The guest's native stack. QuickJS's own limit (1 MiB of its C stack in linear memory, a RangeError) comes first:
        // a JS call takes about 350 bytes there and about 700 here, so 8 MiB leaves a wide margin. The calls run on
        // the script's own thread, whose stack is larger still, so a deep recursion can never reach the host's stack.
        c.max_wasm_stack(WASM_STACK);
        c.async_stack_size(WASM_STACK);
        let engine = Engine::new(&c).expect("wasmtime config");
        let module = Module::new(&engine, WASM).expect("sandbox/quickjs.wasm compiles");
        (engine, module)
    })
}

struct Host {
    clock_ms: u64,
    log: Vec<String>,
    log_bytes: usize, // over the whole round, for the 64 KiB cap
    log_dropped: u32,
    mem_cap: u64,
}

impl ResourceLimiter for Host {
    fn memory_growing(&mut self, _current: usize, desired: usize, _max: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired as u64 <= self.mem_cap)
    }
    fn table_growing(&mut self, _current: usize, desired: usize, _max: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired <= 100_000)
    }
}

struct Vm {
    store: Store<Host>,
    mem: Memory,
    buf: usize,
    out: usize,
    load: TypedFunc<(i32, i64), i32>,
    input: TypedFunc<i32, i32>,
    call: TypedFunc<(i32, i64), i32>,
}

const WASI_EBADF: i32 = 8;
const WASI_ENOSYS: i32 = 52;

fn linker(engine: &Engine, module: &Module) -> Linker<Host> {
    let mut l: Linker<Host> = Linker::new(engine);
    l.func_wrap("bb", "fuel", |c: Caller<'_, Host>| c.get_fuel().unwrap_or(0).min(i64::MAX as u64) as i64).unwrap();
    l.func_wrap("bb", "log", |mut c: Caller<'_, Host>, p: i32, n: i32| {
        let mem = match c.get_export("memory") {
            Some(Extern::Memory(m)) => m,
            _ => return,
        };
        let (p, n) = (p as u32 as usize, n as u32 as usize);
        let line = mem.data(&c).get(p..p + n).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        let h = c.data_mut();
        if h.log_bytes + line.len() + 1 > LOG_BYTES {
            h.log_dropped += 1;
        } else {
            h.log_bytes += line.len() + 1;
            h.log.push(line);
        }
    })
    .unwrap();
    // The WASI calls libc makes, answered with fixed values. Anything else returns ENOSYS.
    for imp in module.imports() {
        if imp.module() != "wasi_snapshot_preview1" {
            continue;
        }
        let name = imp.name().to_string();
        let ty = match imp.ty() {
            wasmtime::ExternType::Func(f) => f,
            _ => continue,
        };
        let f = move |mut c: Caller<'_, Host>, args: &[Val], res: &mut [Val]| -> wasmtime::Result<()> {
            let mem = match c.get_export("memory") {
                Some(Extern::Memory(m)) => m,
                _ => wasmtime::bail!("no memory"),
            };
            let put = |c: &mut Caller<'_, Host>, at: i32, bytes: &[u8]| -> wasmtime::Result<()> {
                let at = at as u32 as usize;
                mem.data_mut(c).get_mut(at..at + bytes.len()).ok_or_else(|| wasmtime::format_err!("bad pointer"))?.copy_from_slice(bytes);
                Ok(())
            };
            let code = match name.as_str() {
                "clock_time_get" => {
                    // every clock is the game clock: tick x 50 ms since the round began (Date.now(), performance.now())
                    let ns = c.data().clock_ms * 1_000_000;
                    put(&mut c, args[2].unwrap_i32(), &ns.to_le_bytes())?;
                    0
                }
                "clock_res_get" => {
                    put(&mut c, args[1].unwrap_i32(), &1_000_000u64.to_le_bytes())?;
                    0
                }
                "fd_write" => {
                    // stderr from libc (an abort message): swallowed, reported as written
                    let (iovs, n) = (args[1].unwrap_i32() as u32 as usize, args[2].unwrap_i32() as usize);
                    let mut total = 0u32;
                    for i in 0..n.min(1024) {
                        let d = mem.data(&c);
                        let at = iovs + i * 8 + 4;
                        total += d.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
                    }
                    put(&mut c, args[3].unwrap_i32(), &total.to_le_bytes())?;
                    0
                }
                "random_get" => {
                    let (p, n) = (args[0].unwrap_i32(), args[1].unwrap_i32() as u32 as usize);
                    put(&mut c, p, &vec![0u8; n])?;
                    0
                }
                "environ_sizes_get" | "args_sizes_get" => {
                    put(&mut c, args[0].unwrap_i32(), &0u32.to_le_bytes())?;
                    put(&mut c, args[1].unwrap_i32(), &0u32.to_le_bytes())?;
                    0
                }
                "environ_get" | "args_get" => 0,
                "proc_exit" => wasmtime::bail!("the VM exited (proc_exit {})", args[0].unwrap_i32()),
                n if n.starts_with("fd_") || n.starts_with("path_") => WASI_EBADF,
                _ => WASI_ENOSYS,
            };
            if let Some(r) = res.first_mut() {
                *r = Val::I32(code);
            }
            Ok(())
        };
        l.func_new("wasi_snapshot_preview1", imp.name(), ty, f).unwrap();
    }
    l
}

impl Vm {
    fn new(mem_cap: u64, stack: u32, seed53: u64, log_bytes: usize) -> Result<Vm, String> {
        let (engine, module) = engine_and_module();
        let mut store = Store::new(engine, Host { clock_ms: 0, log: vec![], log_bytes, log_dropped: 0, mem_cap });
        store.limiter(|h| h as &mut dyn ResourceLimiter);
        store.set_fuel(INPUT_FUEL).map_err(|e| e.to_string())?;
        let inst: Instance = linker(engine, module).instantiate(&mut store, module).map_err(|e| format!("the VM didn't start: {e}"))?;
        let mem = inst.get_memory(&mut store, "memory").ok_or("no memory export")?;
        let f0 = |s: &mut Store<Host>, n: &str| inst.get_typed_func::<(), i32>(s, n).map_err(|e| e.to_string());
        if let Some(init) = inst.get_func(&mut store, "_initialize") {
            init.call(&mut store, &[], &mut []).map_err(|e| format!("the VM didn't start: {e}"))?;
        }
        let buf = f0(&mut store, "bb_buf")?.call(&mut store, ()).map_err(|e| e.to_string())? as u32 as usize;
        let out = f0(&mut store, "bb_out")?.call(&mut store, ()).map_err(|e| e.to_string())? as u32 as usize;
        let init = inst.get_typed_func::<(i64, i32), i32>(&mut store, "bb_init").map_err(|e| e.to_string())?;
        let r = init.call(&mut store, (seed53 as i64, stack as i32)).map_err(|e| format!("the VM didn't start: {e}"))?;
        if r != 0 {
            return Err(format!("the VM didn't start (bb_init {r})"));
        }
        Ok(Vm {
            load: inst.get_typed_func(&mut store, "bb_load").map_err(|e| e.to_string())?,
            input: inst.get_typed_func(&mut store, "bb_input").map_err(|e| e.to_string())?,
            call: inst.get_typed_func(&mut store, "bb_call").map_err(|e| e.to_string())?,
            store,
            mem,
            buf,
            out,
        })
    }

    fn write_buf(&mut self, bytes: &[u8]) -> Result<i32, String> {
        if bytes.len() > BUF_SIZE {
            return Err("input too large".into());
        }
        let at = self.buf;
        self.mem.data_mut(&mut self.store)[at..at + bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len() as i32)
    }

    fn read_out(&self, len: i32) -> Answer {
        let len = (len.max(0) as usize).min(OUT_SIZE);
        let bytes = &self.mem.data(&self.store)[self.out..self.out + len];
        let text = String::from_utf8_lossy(bytes);
        serde_json::from_str(&text).map(Answer).unwrap_or_else(|e| Answer::error(&format!("the sandbox's answer didn't parse: {e}")))
    }

    /// Runs a guest call with `hard` fuel and the soft stop at `soft` used. Ok((answer, ops)) or Err((trap, ops)).
    fn run(&mut self, soft: u64, hard: u64, f: impl FnOnce(&mut Vm, i64) -> wasmtime::Result<i32>) -> Result<(Answer, u64), (String, u64)> {
        self.store.set_fuel(hard).map_err(|e| (e.to_string(), 0))?;
        let floor = (hard - soft) as i64;
        let r = f(self, floor);
        let left = self.store.get_fuel().unwrap_or(0);
        let ops = hard.saturating_sub(left);
        match r {
            Ok(len) => Ok((self.read_out(len), ops)),
            Err(e) => {
                let msg = if left == 0 || e.downcast_ref::<wasmtime::Trap>() == Some(&wasmtime::Trap::OutOfFuel) {
                    format!("hard stop: out of ops past {hard}; the VM was thrown away")
                } else {
                    format!("the VM broke ({}); it was thrown away", e.downcast_ref::<wasmtime::Trap>().map(|t| t.to_string()).unwrap_or_else(|| e.to_string()))
                };
                Err((msg, ops))
            }
        }
    }

    fn input(&mut self, json: &str) -> Result<(), String> {
        let n = self.write_buf(json.as_bytes())?;
        self.store.set_fuel(INPUT_FUEL).map_err(|e| e.to_string())?;
        let input = self.input.clone();
        match input.call(&mut self.store, n) {
            Ok(0) => Ok(()),
            Ok(r) => Err(format!("the sandbox couldn't read its input ({r})")),
            Err(e) => Err(format!("the VM broke reading its input ({e}); it was thrown away")),
        }
    }
}

/// The guest's JSON answer.
struct Answer(serde_json::Value);

impl Answer {
    fn error(msg: &str) -> Answer {
        Answer(serde_json::json!({"st": "error", "err": msg}))
    }
    fn status(&self) -> &str {
        self.0["st"].as_str().unwrap_or("error")
    }
    fn err(&self) -> String {
        self.0["err"].as_str().unwrap_or("unknown error").to_string()
    }
}

/// A raw value from the guest: a number (as f64), a boolean, a string, or the name of another type.
enum Raw {
    Num(f64),
    Bool(bool),
    Str(String),
    Other(String),
}

fn raw(v: &serde_json::Value) -> Option<Raw> {
    if v.is_null() {
        return None;
    }
    if let Some(h) = v["n"].as_str() {
        return u64::from_str_radix(h, 16).ok().map(|b| Raw::Num(f64::from_bits(b)));
    }
    if let Some(b) = v["b"].as_u64() {
        return Some(Raw::Bool(b != 0));
    }
    if let Some(s) = v["s"].as_str() {
        return Some(Raw::Str(s.to_string()));
    }
    Some(Raw::Other(v["t"].as_str().unwrap_or("object").to_string()))
}

fn describe(r: &Raw) -> String {
    match r {
        Raw::Num(f) => format!("{f}"),
        Raw::Bool(b) => format!("{b}"),
        Raw::Str(s) => format!("the string {}", json_str(&s.chars().take(20).collect::<String>())),
        Raw::Other(t) => format!("a value of type {t}"),
    }
}

/// x rounded half away from zero to a whole number (Rust's `f64::round`), saturating.
fn round_half_away(x: f64) -> i64 {
    x.round() as i64
}

/// A heading in degrees as tenths, 0..3600.
pub fn heading_of(deg: f64) -> Option<i32> {
    if !deg.is_finite() {
        return None;
    }
    let d = if deg.abs() < 1e12 { deg } else { deg.rem_euclid(360.0) };
    Some(round_half_away(d * 10.0).rem_euclid(3600) as i32)
}

/// Drive -1..1 as thousandths; out of range clamps (±Infinity too), NaN is no number.
pub fn drive_of(d: f64) -> Option<i64> {
    if d.is_nan() {
        return None;
    }
    Some(round_half_away(d.clamp(-1.0, 1.0) * 1000.0))
}

/// A position in tiles as milli; non-finite is no position. Far-off marks are clamped to ±1,000,000 tiles.
pub fn pos_of(p: f64) -> Option<i64> {
    if !p.is_finite() {
        return None;
    }
    Some(round_half_away(p.clamp(-1e6, 1e6) * 1000.0))
}

/// Turns the guest's raw orders into the engine's, with a warning for each bad one.
fn orders_of(a: &serde_json::Value, warnings: &mut Vec<String>) -> Orders {
    let mut o = Orders::default();
    if let Some(t) = a["ret"].as_str() {
        warnings.push(match t {
            "promise" => "tick returned a Promise; return the orders object itself (no orders this tick)".to_string(),
            t => format!("tick returned a {t}, not an object of orders (no orders this tick)"),
        });
        return o;
    }
    let ord = &a["o"];
    if ord.is_null() {
        return o;
    }
    match raw(&ord["drive"]) {
        None => {}
        Some(Raw::Num(d)) => match drive_of(d) {
            Some(v) => o.drive = Some(v),
            None => warnings.push("drive is NaN; ignored".into()),
        },
        Some(r) => warnings.push(format!("drive must be a number from -1 to 1, not {}; ignored", describe(&r))),
    }
    for (key, slot) in [("body", &mut o.body), ("turret", &mut o.turret)] {
        match raw(&ord[key]) {
            None => {}
            Some(Raw::Num(h)) => match heading_of(h) {
                Some(v) => *slot = Some(v),
                None => warnings.push(format!("{key} must be a heading in degrees, not {h}; ignored")),
            },
            Some(r) => warnings.push(format!("{key} must be a heading in degrees, not {}; ignored", describe(&r))),
        }
    }
    match raw(&ord["fire"]) {
        None => {}
        Some(Raw::Bool(b)) => o.fire = b,
        Some(r) => warnings.push(format!("fire must be true or false, not {}; ignored", describe(&r))),
    }
    let m = &ord["marks"];
    if let Some(items) = m["items"].as_array() {
        for (i, it) in items.iter().enumerate() {
            let x = raw(&it["x"]);
            let y = raw(&it["y"]);
            match (x, y) {
                (Some(Raw::Num(x)), Some(Raw::Num(y))) if pos_of(x).is_some() && pos_of(y).is_some() => {
                    let text: String = it["text"].as_str().unwrap_or("").chars().take(MARK_TEXT_CHARS).collect();
                    o.marks.push(Mark { x: pos_of(x).unwrap(), y: pos_of(y).unwrap(), text });
                }
                _ => warnings.push(format!("marks[{i}] needs finite numbers x and y; dropped")),
            }
        }
    } else if let Some(r) = raw(m) {
        warnings.push(format!("marks must be an array of {{x, y, text}}, not {}; ignored", describe(&r)));
    }
    if let Some(extra) = ord["extra"].as_array() {
        for k in extra.iter().filter_map(|k| k.as_str()) {
            warnings.push(format!("unknown order {}; ignored (orders are drive, body, turret, fire, marks)", json_str(k)));
        }
    }
    o
}

/// A tank driven by a JavaScript file. Its VM lives on its own thread (see the stack note in `engine_and_module`).
pub struct Script {
    name: String,
    jobs: mpsc::Sender<Job>,
    replies: mpsc::Receiver<Reply>,
}

enum Job {
    Setup(Box<Game>),
    Tick(Box<View>),
}

impl Script {
    /// `name` goes into the record (the battle command uses `js:` and the script's hash).
    pub fn new(name: &str, source: &[u8], limits: Limits) -> Script {
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (reply_tx, replies) = mpsc::channel::<Reply>();
        let mut core = Core::new(source, limits);
        std::thread::Builder::new()
            .name(format!("script {name}"))
            .stack_size(THREAD_STACK)
            .spawn(move || {
                for job in job_rx {
                    let r = match job {
                        Job::Setup(g) => core.setup(&g),
                        Job::Tick(v) => core.tick(&v),
                    };
                    if reply_tx.send(r).is_err() {
                        break;
                    }
                }
            })
            .expect("a thread for the script");
        Script { name: name.to_string(), jobs, replies }
    }

    /// `js:` and the first 12 hex digits of the script's SHA-256.
    pub fn hash_name(source: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let h: String = Sha256::digest(source).iter().take(6).map(|b| format!("{b:02x}")).collect();
        format!("js:{h}")
    }

    fn ask(&self, job: Job) -> Reply {
        self.jobs.send(job).expect("the script's thread is gone");
        self.replies.recv().expect("the script's thread is gone")
    }
}

impl Controller for Script {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn setup(&mut self, game: &Game) -> Reply {
        self.ask(Job::Setup(Box::new(game.clone())))
    }
    fn tick(&mut self, view: &View) -> Reply {
        self.ask(Job::Tick(Box::new(view.clone())))
    }
}

/// The script and its VM, on the script's thread.
struct Core {
    source: Vec<u8>,
    limits: Limits,
    game: Option<(String, u64)>, // the game as JSON, and the Math.random seed
    vm: Option<Vm>,
    restarts: u32,
    dead: bool,
    log_bytes: usize,
    warnings: u32,
    errors: u32,
}

impl Core {
    fn new(source: &[u8], limits: Limits) -> Core {
        Core {
            source: source.to_vec(),
            limits,
            game: None,
            vm: None,
            restarts: 0,
            dead: false,
            log_bytes: 0,
            warnings: 0,
            errors: 0,
        }
    }

    fn reply(&mut self, outcome: Outcome, ops: u64, error: Option<String>, mut warnings: Vec<String>, orders: Orders) -> Reply {
        let (log, log_dropped, memory) = match self.vm.as_mut() {
            Some(vm) => {
                let memory = vm.mem.data_size(&vm.store) as u64;
                let h = vm.store.data_mut();
                self.log_bytes = h.log_bytes;
                (std::mem::take(&mut h.log), std::mem::take(&mut h.log_dropped), memory)
            }
            None => (vec![], 0, 0),
        };
        // a script that warns or fails every tick would fill its record: keep the first ones whole
        let before = self.warnings;
        self.warnings += warnings.len() as u32;
        if before >= WARNINGS_KEPT {
            warnings.clear();
        } else if self.warnings > WARNINGS_KEPT {
            warnings.truncate((WARNINGS_KEPT - before) as usize);
            warnings.push(format!("later warnings this round are not recorded (the first {WARNINGS_KEPT} are)"));
        }
        let error = error.map(|e| {
            self.errors += 1;
            if self.errors > FULL_ERRORS_KEPT {
                e.lines().next().unwrap_or("").chars().take(200).collect()
            } else {
                e
            }
        });
        Reply { orders, ops, outcome, error, warnings, log, log_dropped, memory }
    }

    /// Throws the VM away after a hard stop or a break; the 100th restart makes the script dead.
    fn broke(&mut self, msg: String, ops: u64) -> Reply {
        // keep the log lines it wrote before it broke
        let r = self.reply(Outcome::Restart, ops, None, vec![], Orders::default());
        self.vm = None;
        self.restarts += 1;
        let mut msg = msg;
        if self.restarts >= self.limits.restarts {
            self.dead = true;
            msg = format!("{msg}\ndead script: {} restarts this round; no more orders this round", self.restarts);
        }
        Reply { error: Some(msg), ..r }
    }

    /// A new VM: the top level and `setup`, under the setup budget. Ok(ops) or the reply of a failure.
    fn start(&mut self) -> Result<(u64, Option<(Outcome, String)>), Reply> {
        let (game, seed) = self.game.clone().expect("setup first");
        let vm = Vm::new(self.limits.memory, self.limits.js_stack, seed, self.log_bytes);
        let mut vm = match vm {
            Ok(v) => v,
            Err(e) => return Err(self.broke(e, 0)),
        };
        if self.source.len() > self.limits.source_bytes {
            self.dead = true;
            return Err(Reply {
                outcome: Outcome::Dead,
                error: Some(format!("tank.js is {} bytes; the limit is {}", self.source.len(), self.limits.source_bytes)),
                ..Reply::ok(Orders::default())
            });
        }
        let n = vm.write_buf(&self.source).map_err(|e| Reply { outcome: Outcome::Error, error: Some(e), ..Reply::ok(Orders::default()) })?;
        self.vm = Some(vm);
        let (soft, hard) = (self.limits.setup_ops, self.limits.hard(self.limits.setup_ops));
        let vm = self.vm.as_mut().unwrap();
        let load = vm.load.clone();
        let first = vm.run(soft, hard, |vm, floor| load.call(&mut vm.store, (n, floor)));
        let (a, ops1) = match first {
            Ok(x) => x,
            Err((msg, ops)) => return Err(self.broke(msg, ops)),
        };
        let mut failed = match a.status() {
            "ok" => None,
            "soft" => Some((Outcome::OutOfOps, format!("out of ops loading tank.js (setup budget {soft})"))),
            _ => Some((Outcome::Error, format!("tank.js failed to load: {}", a.err()))),
        };
        let mut ops = ops1;
        if !matches!(&failed, Some((Outcome::OutOfOps, _))) {
            if let Err(e) = vm.input(&game) {
                return Err(self.broke(e, ops));
            }
            let call = vm.call.clone();
            let soft2 = soft.saturating_sub(ops1);
            let r = vm.run(soft2, self.limits.hard(soft).saturating_sub(ops1).max(soft2), |vm, floor| call.call(&mut vm.store, (0, floor)));
            match r {
                Ok((a, o)) => {
                    ops += o;
                    match a.status() {
                        "ok" => {}
                        "soft" => failed = Some((Outcome::OutOfOps, format!("setup ran out of ops (budget {soft}); what it stored stays"))),
                        _ => failed = Some((Outcome::Error, format!("setup threw: {}", a.err()))),
                    }
                }
                Err((msg, o)) => return Err(self.broke(msg, ops + o)),
            }
        }
        Ok((ops, failed))
    }
}

/// A controller from a name: a house bot (`hunter`), a trick bot, a Rust test bot (`seeker`), or a path to a `.js` file. Also returns the script's bytes.
pub fn controller(spec: &str) -> Result<(Box<dyn Controller>, Option<Vec<u8>>), String> {
    if spec.ends_with(".js") || spec.contains('/') {
        let src = std::fs::read(spec).map_err(|e| format!("{spec}: {e}"))?;
        let name = Script::hash_name(&src);
        return Ok((Box::new(Script::new(&name, &src, Limits::BB1)), Some(src)));
    }
    if let Some(src) = crate::house::source(spec) {
        let src = src.into_bytes();
        let name = format!("{spec}:{}", &Script::hash_name(&src)[3..]);
        return Ok((Box::new(Script::new(&name, &src, Limits::BB1)), Some(src)));
    }
    crate::bots::by_name(spec).map(|b| (b, None)).ok_or_else(|| {
        format!(
            "unknown bot {spec:?} (have: {}, {}, {}, or a path to a .js file)",
            crate::house::HOUSE.join(", "),
            crate::house::TRICKS.join(", "),
            crate::bots::NAMES.join(", ")
        )
    })
}

/// The game as the script's `setup(game)` gets it.
pub fn game_json(g: &Game) -> String {
    let rows: Vec<String> = g.map.rows().iter().map(|r| json_str(r)).collect();
    let rects: Vec<String> = g.map.rects().iter().map(|r| format!("[{},{},{},{}]", r[0], r[1], r[2], r[3])).collect();
    format!(
        "{{\"width\":{},\"height\":{},\"walls\":[{}],\"rects\":[{}],\"me\":{{\"x\":{},\"y\":{}}},\"enemy\":{{\"x\":{},\"y\":{}}},\"side\":{},\"round\":{},\"score\":{{\"me\":{},\"enemy\":{}}},\"seed\":{},\"rules\":{}}}",
        g.map.width,
        g.map.height,
        rows.join(","),
        rects.join(","),
        milli(g.me_start.0),
        milli(g.me_start.1),
        milli(g.enemy_start.0),
        milli(g.enemy_start.1),
        json_str(g.side),
        g.round,
        g.score[0],
        g.score[1],
        seed53(g.seed),
        g.rules.to_json()
    )
}

/// The seed a script sees as `game.seed`: the tank's 64-bit seed cut to 53 bits, so a JS number holds it exactly.
pub fn seed53(seed: u64) -> u64 {
    seed >> 11
}

/// The view as the script's `tick(view)` gets it.
pub fn view_json(v: &View) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(512);
    let m = &v.me;
    write!(
        s,
        "{{\"tick\":{},\"me\":{{\"x\":{},\"y\":{},\"hull\":{},\"speed\":{},\"turret\":{},\"armour\":{},\"reload\":{}}},\"enemy\":",
        v.tick,
        milli(m.x),
        milli(m.y),
        deci(m.hull as i64),
        milli(m.speed),
        deci(m.turret as i64),
        m.armour,
        m.reload
    )
    .unwrap();
    match &v.enemy {
        None => s.push_str("null"),
        Some(e) => write!(
            s,
            "{{\"x\":{},\"y\":{},\"hull\":{},\"speed\":{},\"turret\":{},\"armour\":{}}}",
            milli(e.x),
            milli(e.y),
            deci(e.hull as i64),
            milli(e.speed),
            deci(e.turret as i64),
            e.armour
        )
        .unwrap(),
    }
    s.push_str(",\"shells\":[");
    for (i, sh) in v.shells.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        write!(s, "{{\"x\":{},\"y\":{},\"heading\":{},\"mine\":{}}}", milli(sh.x), milli(sh.y), deci(sh.heading as i64), sh.mine).unwrap();
    }
    let [x1, y1, x2, y2] = v.zone;
    write!(s, "],\"zone\":{{\"x1\":{},\"y1\":{},\"x2\":{},\"y2\":{}}},\"ops\":{},\"last\":[", milli(x1), milli(y1), milli(x2), milli(y2), v.ops).unwrap();
    for (i, h) in v.last.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        match h {
            Happening::Hit { damage, heading } => write!(s, "{{\"type\":\"hit\",\"damage\":{damage},\"heading\":{}}}", deci(*heading as i64)).unwrap(),
            Happening::ShellHit => s.push_str("{\"type\":\"enemyHit\"}"),
            Happening::ShellBurst { x, y } => write!(s, "{{\"type\":\"burst\",\"x\":{},\"y\":{}}}", milli(*x), milli(*y)).unwrap(),
            Happening::StoppedByWall => s.push_str("{\"type\":\"bump\",\"by\":\"wall\"}"),
            Happening::StoppedByTank => s.push_str("{\"type\":\"bump\",\"by\":\"tank\"}"),
            Happening::Zone { damage } => write!(s, "{{\"type\":\"zone\",\"damage\":{damage}}}").unwrap(),
            Happening::ScriptFailed => s.push_str("{\"type\":\"failed\"}"),
        }
    }
    s.push_str("]}");
    s
}

impl Core {
    fn setup(&mut self, game: &Game) -> Reply {
        self.game = Some((game_json(game), seed53(game.seed)));
        match self.start() {
            Err(r) => r,
            Ok((ops, None)) => Reply { ops, ..self.reply(Outcome::Ok, ops, None, vec![], Orders::default()) },
            Ok((ops, Some((outcome, msg)))) => self.reply(outcome, ops, Some(msg), vec![], Orders::default()),
        }
    }

    fn tick(&mut self, view: &View) -> Reply {
        if self.dead {
            return Reply { outcome: Outcome::Dead, ..Reply::ok(Orders::default()) };
        }
        let mut pre_log = vec![];
        let mut pre_dropped = 0;
        let mut pre_err = None;
        if self.vm.is_none() {
            // a restart: a new VM, and setup again, before this tick's call
            match self.start() {
                Err(r) => return r,
                Ok((_, failed)) => {
                    let h = self.vm.as_mut().unwrap().store.data_mut();
                    pre_log = std::mem::take(&mut h.log);
                    pre_dropped = std::mem::take(&mut h.log_dropped);
                    pre_err = failed.map(|f| f.1);
                }
            }
        }
        let vm = self.vm.as_mut().unwrap();
        vm.store.data_mut().clock_ms = view.tick as u64 * 50;
        if let Err(e) = vm.input(&view_json(view)) {
            return self.broke(e, 0);
        }
        let (soft, hard) = (self.limits.tick_ops, self.limits.hard(self.limits.tick_ops));
        let call = vm.call.clone();
        let r = vm.run(soft, hard, |vm, floor| call.call(&mut vm.store, (1, floor)));
        let mut reply = match r {
            Err((msg, ops)) => self.broke(msg, ops),
            Ok((a, ops)) => match a.status() {
                "ok" => {
                    let mut w = vec![];
                    let o = orders_of(&a.0, &mut w);
                    self.reply(Outcome::Ok, ops, None, w, o)
                }
                "soft" => self.reply(Outcome::OutOfOps, ops, Some(format!("out of ops: tick used its {soft}; stopped")), vec![], Orders::default()),
                _ => self.reply(Outcome::Error, ops, Some(a.err()), vec![], Orders::default()),
            },
        };
        if !pre_log.is_empty() || pre_dropped > 0 {
            pre_log.append(&mut reply.log);
            reply.log = pre_log;
            reply.log_dropped += pre_dropped;
        }
        if let Some(e) = pre_err {
            // setup failing after a restart goes into the record as a warning; the tick's own outcome stands
            reply.warnings.insert(0, format!("after the restart, {e}"));
        }
        reply
    }
}
