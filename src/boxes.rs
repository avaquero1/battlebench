//! The model's box (design 2.7, box 1) and the local settings the runner and the lanes read.
//!
//! The box is bwrap with every namespace unshared: no network, its own pids, host name and IPC. It sees:
//!   /work          the side's workspace (read-write): the pack, `tank.js`, `rounds/k/`, `scripts/`, `notes/`
//!   /home/model    the side's home (read-write, kept for the whole match: a CLI's config across resumes)
//!   /run/arena     the folder of the side's practice arena socket (read-only): the box's only way out
//!   /opt/arena/bin the thin `arena` client, also as `budget`
//!   /usr, /etc     the workbench image (`workbench/build.sh`), or the host's /usr with a minimal /etc
//!   --ro-at SRC DEST  what a lane adds read-only (the Claude lane: its CLI, the proxy's socket folder, its bridge)
//! It does not see /home, the match folder, the other side, the engine, the house bots or any secret.
//!
//! Its caps (`box.json`'s `caps`, which the runner writes from the settings' `box` block) sit far
//! above any real use; they keep one side from filling the host's disk or memory:
//!   memory     a systemd user scope around the whole box with `MemoryMax` and no swap (its processes, and every tmpfs
//!              page they write), when the runner found systemd; else none (said in match.json). Past it the kernel
//!              kills the box's biggest process (a model's runaway program, as on any machine) and the box goes on
//!   /tmp       a tmpfs of `tmp_bytes`; /dev/shm and /run small tmpfs; `/` and `/dev` read-only (they are tmpfs too)
//!   files      no file bigger than `file_bytes` (RLIMIT_FSIZE, the side's disk cap `box.disk_bytes`). The runner
//!              checks home/ + work/ against the cap while a turn runs (src/runner.rs, `over_disk`).
//!
//! The settings: `BB_CONFIG` (a JSON file), else `battlebench.local.json` at the root (git-ignored), else
//! `config.example.json` (the defaults, all relative to the root). Every path (the price file, the match folder, the
//! workbench, a lane's CLI and token file, the hook) comes from the settings or an environment variable, never the code.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder of the code, the pack, the lanes and the prices: BB_ROOT, else the folder two levels above the binary
/// (`target/release/battlebench`) when it has `pack/`, else the current folder.
pub fn root() -> PathBuf {
    if let Some(r) = std::env::var_os("BB_ROOT") {
        return PathBuf::from(r);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(r) = exe.parent().and_then(Path::parent).and_then(Path::parent) {
            if r.join("pack").is_dir() && r.join("lanes").is_dir() {
                return r.to_path_buf();
            }
        }
    }
    PathBuf::from(".")
}

/// The local settings.
pub struct Config {
    pub root: PathBuf,
    pub file: Option<PathBuf>,
    pub v: Value,
}

impl Config {
    pub fn load(root: &Path) -> Result<Config, String> {
        let file = match std::env::var_os("BB_CONFIG") {
            Some(f) => Some(PathBuf::from(f)),
            None => Some(root.join("battlebench.local.json")).filter(|p| p.is_file()).or(Some(root.join("config.example.json")).filter(|p| p.is_file())),
        };
        let v = match &file {
            Some(f) => serde_json::from_str(&std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?).map_err(|e| format!("{}: {e}", f.display()))?,
            None => Value::Object(Default::default()),
        };
        Ok(Config { root: root.to_path_buf(), file, v })
    }

    /// A path setting (a JSON pointer such as `/claude/cli`): `~/` is the home folder, a relative path is under the root.
    pub fn path(&self, ptr: &str) -> Option<PathBuf> {
        self.v.pointer(ptr).and_then(Value::as_str).map(|s| expand(&self.root, s))
    }
}

pub fn expand(root: &Path, s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = std::env::var_os("HOME") {
            return PathBuf::from(h).join(rest);
        }
    }
    let p = PathBuf::from(s);
    if p.is_absolute() {
        p
    } else {
        root.join(p)
    }
}

/// What the box's system is: the workbench image (a folder with `usr/` and `etc/`), or the host's /usr.
pub fn workbench(cfg: &Config) -> Option<PathBuf> {
    let p = cfg.path("/workbench")?;
    p.join("usr/bin/bash").exists().then_some(p)
}

/// A minimal /etc for a box on the host's /usr: a user, a host name, git's identity. No file of the host's /etc.
pub fn write_min_etc(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let (uid, gid) = ids();
    let files = [
        ("passwd", format!("root:x:0:0::/root:/bin/bash\nmodel:x:{uid}:{gid}:model:/home/model:/bin/bash\nnobody:x:65534:65534::/:/usr/bin/nologin\n")),
        ("group", format!("root:x:0:\nmodel:x:{gid}:\nnobody:x:65534:\n")),
        ("nsswitch.conf", "passwd: files\ngroup: files\nhosts: files\n".into()),
        ("hosts", "127.0.0.1 localhost\n::1 localhost\n".into()),
        ("hostname", "bench\n".into()),
        ("gitconfig", "[user]\n\tname = model\n\temail = model@bench.invalid\n[init]\n\tdefaultBranch = main\n[safe]\n\tdirectory = *\n".into()),
        ("bash.bashrc", "PS1='[bench \\W]\\$ '\n".into()),
        ("profile", "[ -f /etc/bash.bashrc ] && . /etc/bash.bashrc\n".into()),
    ];
    for (n, body) in files {
        std::fs::write(dir.join(n), body)?;
    }
    Ok(())
}

/// The caller's uid and gid (the box maps them to themselves), read from /proc without libc.
fn ids() -> (u32, u32) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| s.lines().find(|l| l.starts_with(name)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(1000);
    (field("Uid:"), field("Gid:"))
}

/// /tmp's size when the settings don't say (`box.tmp_bytes`).
pub const TMP_BYTES: u64 = 2 << 30;
/// /dev/shm's size.
pub const SHM_BYTES: u64 = 256 << 20;
/// /run's size: the box's own files there are none (its sockets are bind mounts).
pub const RUN_BYTES: u64 = 16 << 20;
/// A side's disk cap (home/ + work/) and its largest file when the settings don't say (`box.disk_bytes`).
pub const DISK_BYTES: u64 = 2 << 30;

/// The box's caps (the module's note).
#[derive(Clone, Debug, PartialEq)]
pub struct BoxCaps {
    /// systemd's `MemoryMax` for the box's scope, or None: no memory cap.
    pub memory_max: Option<String>,
    pub tmp_bytes: u64,
    pub file_bytes: u64,
}

impl Default for BoxCaps {
    fn default() -> BoxCaps {
        BoxCaps { memory_max: None, tmp_bytes: TMP_BYTES, file_bytes: DISK_BYTES }
    }
}

/// The box of one side, as the runner set it up: `SIDE/box.json` says what system and client it gets, and its caps.
pub struct ModelBox {
    pub side: PathBuf,
    pub system: PathBuf, // a workbench image, or "" for the host's /usr
    pub etc: PathBuf,
    pub arena_bin: PathBuf,
    pub caps: BoxCaps,
}

impl ModelBox {
    pub fn load(side: &Path) -> Result<ModelBox, String> {
        let f = side.join("box.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).map_err(|e| format!("{}: {e} (the runner writes it)", f.display()))?).map_err(|e| e.to_string())?;
        let s = |k: &str| PathBuf::from(v[k].as_str().unwrap_or(""));
        // a box.json without caps (an older one) gets the default sizes and no memory cap
        let c = &v["caps"];
        let d = BoxCaps::default();
        let caps = BoxCaps {
            memory_max: c["memory_max"].as_str().map(String::from),
            tmp_bytes: c["tmp_bytes"].as_u64().unwrap_or(d.tmp_bytes),
            file_bytes: c["file_bytes"].as_u64().unwrap_or(d.file_bytes),
        };
        Ok(ModelBox { side: side.to_path_buf(), system: s("system"), etc: s("etc"), arena_bin: s("arena_bin"), caps })
    }

    pub fn save(&self) -> std::io::Result<()> {
        let v = serde_json::json!({
            "system": self.system.to_string_lossy(), "etc": self.etc.to_string_lossy(), "arena_bin": self.arena_bin.to_string_lossy(),
            "caps": {"memory_max": self.caps.memory_max, "tmp_bytes": self.caps.tmp_bytes, "file_bytes": self.caps.file_bytes},
        });
        std::fs::write(self.side.join("box.json"), serde_json::to_string_pretty(&v).unwrap() + "\n")
    }

    /// bwrap's options for this box, plus a lane's read-only extras and environment.
    pub fn options(&self, extra: &[(PathBuf, String)], env: &[(String, String)]) -> Vec<String> {
        let p = |x: &Path| x.to_string_lossy().to_string();
        let usr = if self.system.as_os_str().is_empty() { PathBuf::from("/usr") } else { self.system.join("usr") };
        let mut a: Vec<String> = ["--unshare-all", "--die-with-parent", "--new-session", "--hostname", "bench"].map(String::from).to_vec();
        a.extend(["--ro-bind".into(), p(&usr), "/usr".into()]);
        for (l, t) in [("/bin", "usr/bin"), ("/sbin", "usr/bin"), ("/lib", "usr/lib"), ("/lib64", "usr/lib")] {
            a.extend(["--symlink".into(), t.into(), l.into()]);
        }
        a.extend(["--ro-bind".into(), p(&self.etc), "/etc".into()]);
        a.extend(["--proc", "/proc", "--dev", "/dev"].map(String::from));
        // every writable tmpfs gets a size (bwrap's default is half the host's RAM)
        for (size, dest) in [(SHM_BYTES, "/dev/shm"), (self.caps.tmp_bytes, "/tmp"), (RUN_BYTES, "/run")] {
            a.extend(["--size".into(), size.to_string(), "--tmpfs".into(), dest.into()]);
        }
        a.extend(["--dir", "/home"].map(String::from));
        a.extend(["--bind".into(), p(&self.side.join("home")), "/home/model".into()]);
        a.extend(["--bind".into(), p(&self.side.join("work")), "/work".into()]);
        a.extend(["--ro-bind".into(), p(&self.side.join("arena")), "/run/arena".into()]);
        a.extend(["--ro-bind".into(), p(&self.arena_bin), "/opt/arena/bin/arena".into()]);
        a.extend(["--ro-bind".into(), p(&self.arena_bin), "/opt/arena/bin/budget".into()]);
        for (src, dest) in extra {
            a.extend(["--ro-bind".into(), p(src), dest.clone()]);
        }
        // the root and /dev are unsized tmpfs: read-only once everything is mounted (not recursive: the mounts in them
        // keep their own modes)
        a.extend(["--remount-ro", "/", "--remount-ro", "/dev"].map(String::from));
        a.extend(["--chdir", "/work", "--clearenv"].map(String::from));
        let base = [
            ("PATH", "/opt/arena/bin:/usr/local/bin:/usr/bin"),
            ("HOME", "/home/model"),
            ("USER", "model"),
            ("LOGNAME", "model"),
            ("LANG", "C.UTF-8"),
            ("TERM", "dumb"),
            ("SHELL", "/bin/bash"),
            ("TMPDIR", "/tmp"),
            ("BB_ARENA_SOCKET", "/run/arena/arena.sock"),
        ];
        for (k, v) in base.iter().map(|(k, v)| (k.to_string(), v.to_string())).chain(env.iter().cloned()) {
            a.extend(["--setenv".into(), k, v]);
        }
        a
    }

    /// The command that runs `cmd` in the box. The options go to bwrap through a file on fd 3 (`--args`), so the
    /// command lines inside the box show no host paths. bwrap runs under `prlimit`: the file cap, and a core limit of 1
    /// byte, which the kernel reads as "no core dump at all" (a file over the cap gets SIGXFSZ, and its core would go to
    /// the host's crash handler). With a memory cap it runs in a systemd user scope of its own. Each step execs, so the
    /// box keeps the caller's pid and parent (`--die-with-parent`).
    pub fn command(&self, extra: &[(PathBuf, String)], env: &[(String, String)], cmd: &[String]) -> std::io::Result<Command> {
        let opts = self.options(extra, env);
        let dir = self.side.join("box");
        std::fs::create_dir_all(&dir)?;
        let f = dir.join(format!("args.{}", std::process::id()));
        let mut bytes = vec![];
        for o in &opts {
            bytes.extend_from_slice(o.as_bytes());
            bytes.push(0);
        }
        std::fs::write(&f, bytes)?;
        let sh = format!("exec 3<\"$0\" && exec prlimit --fsize={} --core=1 -- bwrap --args 3 \"$@\"", self.caps.file_bytes);
        let mut c = match &self.caps.memory_max {
            Some(mem) => {
                let side: String = self.side.file_name().map(|n| n.to_string_lossy().chars().filter(char::is_ascii_alphanumeric).collect()).unwrap_or_default();
                let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
                let mut c = Command::new("systemd-run");
                c.args(["--user", "--scope", "--quiet", "--collect"]).arg(format!("--unit=bb-box-{side}-{}-{nanos:08x}", std::process::id()));
                c.arg("-p").arg(format!("MemoryMax={mem}")).args(["-p", "MemorySwapMax=0", "-p", "OOMPolicy=continue", "--", "sh"]);
                c
            }
            None => Command::new("sh"),
        };
        c.arg("-c").arg(sh).arg(&f).args(cmd);
        Ok(c)
    }
}
