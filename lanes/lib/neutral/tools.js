'use strict';
// The five tools of the neutral harness (design 2), run in the box. Provider-independent: each takes its arguments (a
// plain object) and returns { text, isError, log } where `log` is the tool-log line (lanes/README.md: shell as Bash,
// edit_file as Edit, write_file as Write, read_file as Read), or null for end_turn.
//   - paths are relative to the work folder, or absolute: the box is the sandbox;
//   - a result over CAPS.resultChars has its middle cut, and the cut is marked;
//   - a shell command's output goes to a file, not a pipe: bash's own end ends the call, so `cmd > f 2>&1 &` returns at
//     once and the job keeps running. A command past its time gets SIGTERM, then SIGKILL 5 s later, to its whole process
//     group. Jobs still running at the end of the turn are stopped (killAll).
const cp = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { ERRORS, NO_LINES, CAPS } = require('./texts');

const isObj = (x) => !!x && typeof x === 'object' && !Array.isArray(x);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** `s` with its middle cut when it is longer than `cap`: the first and last cap/2 characters and a mark between. */
function cutMiddle(s, cap = CAPS.resultChars, total = null) {
    if (s.length <= cap) return s;
    const half = Math.floor(cap / 2);
    let head = s.slice(0, half), tail = s.slice(s.length - half);
    // never end on half of a surrogate pair
    if (/[\ud800-\udbff]$/.test(head)) head = head.slice(0, -1);
    if (/^[\udc00-\udfff]/.test(tail)) tail = tail.slice(1);
    const n = (total === null ? s.length : total) - head.length - tail.length;
    return `${head}\n${ERRORS.cut(n)}\n${tail}`;
}

/** The text of a file written by a command, middle cut when it is long. Reads the ends only of a very big file. */
function readOutput(file, cap = CAPS.resultChars) {
    let size = 0;
    try { size = fs.statSync(file).size; } catch (e) { return ''; }
    if (size <= cap * 8) return cutMiddle(fs.readFileSync(file).toString('utf8'), cap);
    const fd = fs.openSync(file, 'r');
    try {
        const half = Math.floor(cap / 2), a = Buffer.alloc(half), b = Buffer.alloc(half);
        fs.readSync(fd, a, 0, half, 0);
        fs.readSync(fd, b, 0, half, size - half);
        const head = a.toString('utf8'), tail = b.toString('utf8');
        return `${head}\n${ERRORS.cut(Math.max(0, size - head.length - tail.length))}\n${tail}`;
    } finally { fs.closeSync(fd); }
}

class Tools {
    /** `work`: the folder relative paths are in (/work in the box). `env`: what a command's environment is made from. */
    constructor({ work = '/work', tmp = os.tmpdir(), env = process.env } = {}) {
        this.work = work;
        this.tmp = tmp;
        this.env = Object.assign({}, env);
        // the harness's own settings and the lane's (model, effort, resume) stay out of a command's environment; the arena's socket stays
        for (const k of Object.keys(this.env)) if (k.startsWith('BB_') && k !== 'BB_ARENA_SOCKET') delete this.env[k];
        this.groups = new Set();   // process groups of every command started this turn
        this.live = new Set();     // commands running now: { stop(graceMs) }
        this.n = 0;
    }

    abs(p) { return path.resolve(this.work, p); }

    /** Why the arguments are not valid, or null. */
    check(name, a) {
        if (!isObj(a)) return 'the arguments are not an object';
        const str = (k) => (typeof a[k] === 'string' ? null : `${k} must be a string`);
        const num = (k) => (a[k] === undefined || a[k] === null || (typeof a[k] === 'number' && Number.isFinite(a[k])) ? null : `${k} must be a number`);
        switch (name) {
        case 'shell': {
            const e = str('command') || num('timeout_s');
            if (e) return e;
            if (a.timeout_s !== undefined && a.timeout_s !== null && !(a.timeout_s > 0)) return 'timeout_s must be more than 0';
            return null;
        }
        case 'read_file': {
            const e = str('path') || num('offset') || num('limit');
            if (e) return e;
            if (a.path === '') return 'path is empty';
            if (a.offset !== undefined && a.offset !== null && !(a.offset >= 1)) return 'offset must be 1 or more';
            if (a.limit !== undefined && a.limit !== null && !(a.limit >= 1)) return 'limit must be 1 or more';
            return null;
        }
        case 'write_file': return str('path') || str('content') || (a.path === '' ? 'path is empty' : null);
        case 'edit_file': {
            const e = str('path') || str('old_text') || str('new_text');
            if (e) return e;
            if (a.path === '') return 'path is empty';
            if (a.old_text === '') return 'old_text is empty';
            if (a.old_text === a.new_text) return 'old_text and new_text are the same';
            if (a.replace_all !== undefined && a.replace_all !== null && typeof a.replace_all !== 'boolean') return 'replace_all must be true or false';
            return null;
        }
        default: return null;
        }
    }

    /** The tool-log line for a call (before the result is known: `is_error` is added by the caller). */
    logLine(name, a) {
        if (!isObj(a)) return null;
        switch (name) {
        case 'shell': return { name: 'Bash', input: { command: String(a.command) } };
        case 'read_file': return { name: 'Read', input: { file_path: this.abs(String(a.path)) } };
        case 'write_file': return { name: 'Write', input: { file_path: this.abs(String(a.path)) } };
        case 'edit_file': return { name: 'Edit', input: { file_path: this.abs(String(a.path)) } };
        default: return null;
        }
    }

    /** Runs one tool call. Never throws: a failure is a result with isError. */
    async run(name, a) {
        const t = { text: '', isError: false };
        try {
            if (!['shell', 'read_file', 'write_file', 'edit_file'].includes(name)) return Object.assign(t, { text: ERRORS.unknownTool(name), isError: true });
            const bad = this.check(name, a);
            if (bad) return Object.assign(t, { text: ERRORS.badArguments(bad), isError: true });
            return Object.assign(t, await this[name](a));
        } catch (e) {
            return Object.assign(t, { text: `${e.code || 'error'}: ${e.message}`, isError: true });
        }
    }

    async shell(a) {
        const timeoutS = Math.min(a.timeout_s === undefined || a.timeout_s === null ? CAPS.shellDefaultS : a.timeout_s, CAPS.shellMaxS);
        const file = path.join(this.tmp, `bbn-out-${process.pid}-${++this.n}.txt`);
        const fd = fs.openSync(file, 'w');
        let child;
        try {
            child = cp.spawn('bash', ['-c', a.command], { cwd: this.work, env: this.env, stdio: ['ignore', fd, fd], detached: true });
        } finally { fs.closeSync(fd); }
        if (!child.pid) { // bash itself could not start
            const err = await new Promise((r) => child.once('error', r));
            fs.rmSync(file, { force: true });
            return { text: `error: ${err.message}`, isError: true };
        }
        const pgid = child.pid;
        this.groups.add(pgid);
        const killGroup = (sig) => { try { process.kill(-pgid, sig); } catch (e) { /* none left */ } };
        let why = null, exit = null;
        const stop = (reason, killAfterS = CAPS.killAfterS) => {
            if (why || exit) return;
            why = reason;
            killGroup('SIGTERM');
            setTimeout(() => killGroup('SIGKILL'), killAfterS * 1000).unref();
        };
        // the runner's cut: the command may finish within graceS, then it is stopped
        const handle = { stop: (graceS) => { if (!exit && !why) { clearTimeout(timer); timer = setTimeout(() => stop('cut', CAPS.interruptKillS), graceS * 1000); } } };
        let timer = setTimeout(() => stop('time'), timeoutS * 1000);
        const sizeCheck = setInterval(() => {
            try { if (fs.statSync(file).size > CAPS.outputMaxMB * 1024 * 1024) stop('output'); } catch (e) { /* gone */ }
        }, 500);
        this.live.add(handle);
        exit = await new Promise((r) => child.once('exit', (code, sig) => r({ code, sig })));
        clearTimeout(timer); clearInterval(sizeCheck); this.live.delete(handle);
        const output = readOutput(file);
        fs.rmSync(file, { force: true });
        if (why === 'time') return { text: `${ERRORS.timedOut(Math.round(timeoutS))}${output ? `\n${output}` : ''}`, isError: true };
        if (why === 'cut') return { text: `${ERRORS.stoppedAtEnd}${output ? `\n${output}` : ''}`, isError: true };
        if (why === 'output') return { text: `${ERRORS.outputLimit(CAPS.outputMaxMB)}\n${output}`, isError: true };
        const code = exit.code === null ? 128 + (require('os').constants.signals[exit.sig] || 0) : exit.code;
        return { text: `exit code: ${code}${output ? `\n${output}` : ''}`, isError: code !== 0 };
    }

    async read_file(a) {
        const p = this.abs(a.path);
        let st;
        try { st = fs.statSync(p); } catch (e) { return { text: ERRORS.noFile(a.path), isError: true }; }
        if (st.isDirectory()) return { text: ERRORS.badArguments(`${a.path} is a folder, not a file`), isError: true };
        if (st.size > CAPS.readFileMaxMB * 1024 * 1024) return { text: ERRORS.badArguments(`${a.path} is over ${CAPS.readFileMaxMB} MB: read part of it with the shell`), isError: true };
        const text = fs.readFileSync(p).toString('utf8');
        const lines = text.split('\n');
        if (lines.length && lines[lines.length - 1] === '') lines.pop();
        const first = Math.floor(a.offset === undefined || a.offset === null ? 1 : a.offset);
        const limit = Math.floor(a.limit === undefined || a.limit === null ? CAPS.readLimit : a.limit);
        const part = lines.slice(first - 1, first - 1 + limit);
        if (!part.length) return { text: NO_LINES, isError: false };
        return { text: cutMiddle(part.map((l, i) => `${String(first + i).padStart(6)}\t${l}`).join('\n')), isError: false };
    }

    async write_file(a) {
        const p = this.abs(a.path);
        fs.mkdirSync(path.dirname(p), { recursive: true });
        fs.writeFileSync(p, a.content);
        return { text: `Wrote ${a.path} (${a.content.length} characters).`, isError: false };
    }

    async edit_file(a) {
        const p = this.abs(a.path);
        let text;
        try { text = fs.readFileSync(p, 'utf8'); } catch (e) { return { text: ERRORS.noFile(a.path), isError: true }; }
        const parts = text.split(a.old_text);
        const n = parts.length - 1;
        if (n === 0) return { text: ERRORS.oldNotFound(a.path), isError: true };
        if (n > 1 && !a.replace_all) return { text: ERRORS.oldFoundMany(n, a.path), isError: true };
        fs.writeFileSync(p, a.replace_all ? parts.join(a.new_text) : parts[0] + a.new_text + parts.slice(1).join(a.old_text));
        return { text: `Edited ${a.path} (${n === 1 ? '1 replacement' : `${n} replacements`}).`, isError: false };
    }

    /** SIGINT (the runner's cut): a command still running after `graceS` seconds is stopped. */
    interrupt(graceS = CAPS.interruptGraceS) { for (const h of this.live) h.stop(graceS); }

    /** The end of the turn: stop every process group a command started, jobs left in the background included. */
    async killAll() {
        const alive = () => [...this.groups].filter((g) => { try { process.kill(-g, 0); return true; } catch (e) { return false; } });
        if (!alive().length) return;
        for (const g of alive()) { try { process.kill(-g, 'SIGTERM'); } catch (e) { /* gone */ } }
        for (let i = 0; i < 20 && alive().length; i++) await sleep(100);
        for (const g of alive()) { try { process.kill(-g, 'SIGKILL'); } catch (e) { /* gone */ } }
    }
}

module.exports = { Tools, cutMiddle, readOutput };
