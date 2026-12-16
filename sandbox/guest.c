/* Battle Bench (bb1): the guest side of the script sandbox. QuickJS-ng plus this file, compiled once to WebAssembly
 * (sandbox/build.sh) and run by src/sandbox.rs in Wasmtime with fuel. One instance = one VM = one tank's script.
 *
 * The host writes a JSON input (the game for setup, the view for tick) into bb_buf, calls bb_input, then bb_call. The
 * guest writes its answer as JSON into bb_out. Numbers the script returns travel as their 64 bits in hex, so nothing is
 * lost or rounded on the way; the host (Rust) decides what is a good order and what is a warning.
 *
 * Imports: bb.fuel (the fuel left, for the soft stop) and bb.log (one console.log line). The few WASI calls that libc
 * makes are answered by the host with fixed values (the clock is the game clock, tick x 50 ms). */

#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "quickjs.h"

#define BUF_SIZE (1024 * 1024)
#define OUT_SIZE (64 * 1024)
#define LINE_MAX_BYTES 4096
#define TEXT_MAX_BYTES 256
#define ERR_MAX_BYTES 2048
#define MEM_LIMIT (64 * 1024 * 1024)

__attribute__((import_module("bb"), import_name("fuel"))) int64_t bb_fuel(void);
__attribute__((import_module("bb"), import_name("log"))) void bb_log(const char *p, int32_t len);

static char buf[BUF_SIZE + 1];
static char out[OUT_SIZE];
static int out_len;
static int out_full;

static JSRuntime *rt;
static JSContext *ctx;
static JSValue input;
static int64_t soft_floor = INT64_MIN; /* stop the script when the fuel left falls below this */
static int interrupted;
static uint64_t rng[4];

__attribute__((export_name("bb_buf"))) char *bb_buf(void) { return buf; }
__attribute__((export_name("bb_out"))) char *bb_out(void) { return out; }

/* ---- the answer buffer ---- */

static void put(const char *s, int n) {
    if (out_full || out_len + n > OUT_SIZE - 64) {
        out_full = 1;
        return;
    }
    memcpy(out + out_len, s, n);
    out_len += n;
}
static void puts_(const char *s) { put(s, (int)strlen(s)); }

/* A JSON string, cut at `max` bytes on a UTF-8 boundary. */
static void put_str(const char *s, size_t n, size_t max) {
    if (n > max) {
        n = max;
        while (n > 0 && ((unsigned char)s[n] & 0xC0) == 0x80)
            n--;
    }
    put("\"", 1);
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        char e[8];
        if (c == '"' || c == '\\') {
            e[0] = '\\';
            e[1] = (char)c;
            put(e, 2);
        } else if (c < 0x20) {
            snprintf(e, sizeof e, "\\u%04x", c);
            put(e, 6);
        } else {
            put((const char *)&s[i], 1);
        }
    }
    put("\"", 1);
}

static const char *type_name(JSValueConst v) {
    if (JS_IsNumber(v)) return "number";
    if (JS_IsBool(v)) return "boolean";
    if (JS_IsString(v)) return "string";
    if (JS_IsSymbol(v)) return "symbol";
    if (JS_IsBigInt(v)) return "bigint";
    if (JS_IsFunction(ctx, v)) return "function";
    if (JS_IsArray(v)) return "array";
    if (JS_IsNull(v)) return "null";
    if (JS_IsUndefined(v)) return "undefined";
    return "object";
}

/* One raw value: {"n":"<f64 bits>"}, {"b":0|1}, {"s":"..."} or {"t":"<type>"}. */
static void put_val(JSValueConst v) {
    char e[64];
    if (JS_IsNumber(v)) {
        double d;
        uint64_t bits;
        JS_ToFloat64(ctx, &d, v);
        memcpy(&bits, &d, 8);
        snprintf(e, sizeof e, "{\"n\":\"%016llx\"}", (unsigned long long)bits);
        puts_(e);
    } else if (JS_IsBool(v)) {
        puts_(JS_ToBool(ctx, v) ? "{\"b\":1}" : "{\"b\":0}");
    } else if (JS_IsString(v)) {
        size_t n;
        const char *s = JS_ToCStringLen(ctx, &n, v);
        puts_("{\"s\":");
        if (s) {
            put_str(s, n, TEXT_MAX_BYTES);
            JS_FreeCString(ctx, s);
        } else {
            JS_FreeValue(ctx, JS_GetException(ctx));
            puts_("\"\"");
        }
        puts_("}");
    } else {
        snprintf(e, sizeof e, "{\"t\":\"%s\"}", type_name(v));
        puts_(e);
    }
}

/* obj[name] as a raw value; absent when undefined or null. Returns -1 when the getter threw. */
static int put_field(JSValueConst obj, const char *name, int *first) {
    JSValue v = JS_GetPropertyStr(ctx, obj, name);
    if (JS_IsException(v))
        return -1;
    if (!JS_IsUndefined(v) && !JS_IsNull(v)) {
        if (!*first)
            puts_(",");
        *first = 0;
        put_str(name, strlen(name), 64);
        puts_(":");
        put_val(v);
    }
    JS_FreeValue(ctx, v);
    return 0;
}

static const char *ORDER_KEYS[] = {"drive", "body", "turret", "fire", "marks"};

/* The orders object: its known fields as raw values, up to 4 marks, and the names of up to 8 unknown keys. */
static int put_orders(JSValueConst o) {
    int first = 1;
    puts_(",\"o\":{");
    for (int i = 0; i < 4; i++)
        if (put_field(o, ORDER_KEYS[i], &first) < 0)
            return -1;
    JSValue m = JS_GetPropertyStr(ctx, o, "marks");
    if (JS_IsException(m))
        return -1;
    if (JS_IsArray(m)) {
        int64_t len = 0;
        if (JS_GetLength(ctx, m, &len) < 0) {
            JS_FreeValue(ctx, m);
            return -1;
        }
        char e[64];
        snprintf(e, sizeof e, "%s\"marks\":{\"len\":%lld,\"items\":[", first ? "" : ",", (long long)len);
        puts_(e);
        first = 0;
        for (int64_t i = 0; i < len && i < 4; i++) {
            JSValue it = JS_GetPropertyInt64(ctx, m, i);
            if (JS_IsException(it)) {
                JS_FreeValue(ctx, m);
                return -1;
            }
            if (i)
                puts_(",");
            if (JS_IsObject(it) && !JS_IsArray(it) && !JS_IsFunction(ctx, it)) {
                int f2 = 1;
                puts_("{");
                if (put_field(it, "x", &f2) < 0 || put_field(it, "y", &f2) < 0) {
                    JS_FreeValue(ctx, it);
                    JS_FreeValue(ctx, m);
                    return -1;
                }
                JSValue t = JS_GetPropertyStr(ctx, it, "text");
                if (JS_IsException(t)) {
                    JS_FreeValue(ctx, it);
                    JS_FreeValue(ctx, m);
                    return -1;
                }
                if (!JS_IsUndefined(t) && !JS_IsNull(t)) {
                    /* any value is shown as String(value) */
                    size_t n;
                    const char *s = JS_ToCStringLen(ctx, &n, t);
                    if (!s) {
                        JS_FreeValue(ctx, t);
                        JS_FreeValue(ctx, it);
                        JS_FreeValue(ctx, m);
                        return -1;
                    }
                    puts_(f2 ? "\"text\":" : ",\"text\":");
                    put_str(s, n, TEXT_MAX_BYTES);
                    JS_FreeCString(ctx, s);
                }
                JS_FreeValue(ctx, t);
                puts_("}");
            } else {
                puts_("{\"bad\":");
                put_val(it);
                puts_("}");
            }
            JS_FreeValue(ctx, it);
        }
        puts_("]}");
    } else if (!JS_IsUndefined(m) && !JS_IsNull(m)) {
        puts_(first ? "\"marks\":" : ",\"marks\":");
        first = 0;
        put_val(m);
    }
    JS_FreeValue(ctx, m);

    /* unknown own keys (a typo like `turrent` does nothing; the host warns) */
    JSPropertyEnum *tab;
    uint32_t n;
    if (JS_GetOwnPropertyNames(ctx, &tab, &n, o, JS_GPN_STRING_MASK | JS_GPN_ENUM_ONLY) < 0)
        return -1;
    int shown = 0;
    puts_(first ? "\"extra\":[" : ",\"extra\":[");
    for (uint32_t i = 0; i < n; i++) {
        const char *k = JS_AtomToCString(ctx, tab[i].atom);
        if (k) {
            int known = 0;
            for (int j = 0; j < 5; j++)
                if (!strcmp(k, ORDER_KEYS[j]))
                    known = 1;
            if (!known && shown < 8) {
                if (shown)
                    puts_(",");
                put_str(k, strlen(k), 64);
                shown++;
            }
            JS_FreeCString(ctx, k);
        }
    }
    JS_FreePropertyEnum(ctx, tab, n);
    puts_("]}");
    return 0;
}

/* The pending exception as a message with its stack. */
static void put_error(void) {
    JSValue ex = JS_GetException(ctx);
    puts_(",\"err\":");
    if (interrupted) {
        puts_("\"out of ops\"");
        JS_FreeValue(ctx, ex);
        return;
    }
    char msg[ERR_MAX_BYTES + 1];
    size_t len = 0;
    size_t n;
    const char *s = JS_ToCStringLen(ctx, &n, ex);
    if (s) {
        len = n > ERR_MAX_BYTES ? ERR_MAX_BYTES : n;
        memcpy(msg, s, len);
        JS_FreeCString(ctx, s);
    } else {
        JS_FreeValue(ctx, JS_GetException(ctx));
        const char *t = "an exception that can't be shown";
        len = strlen(t);
        memcpy(msg, t, len);
    }
    if (JS_IsError(ex)) {
        JSValue st = JS_GetPropertyStr(ctx, ex, "stack");
        if (JS_IsString(st)) {
            const char *ss = JS_ToCStringLen(ctx, &n, st);
            if (ss) {
                if (len < ERR_MAX_BYTES)
                    msg[len++] = '\n';
                size_t k = n > ERR_MAX_BYTES - len ? ERR_MAX_BYTES - len : n;
                memcpy(msg + len, ss, k);
                len += k;
                JS_FreeCString(ctx, ss);
            }
        } else if (JS_IsException(st)) {
            JS_FreeValue(ctx, JS_GetException(ctx));
        }
        JS_FreeValue(ctx, st);
    }
    put_str(msg, len, ERR_MAX_BYTES);
    JS_FreeValue(ctx, ex);
}

/* ---- console.log and Math.random ---- */

static JSValue js_log(JSContext *c, JSValueConst this_val, int argc, JSValueConst *argv) {
    char line[LINE_MAX_BYTES];
    size_t len = 0;
    for (int i = 0; i < argc && len < LINE_MAX_BYTES; i++) {
        JSValue s;
        if (JS_IsObject(argv[i]) && !JS_IsFunction(c, argv[i]) && !JS_IsError(argv[i])) {
            s = JS_JSONStringify(c, argv[i], JS_UNDEFINED, JS_UNDEFINED);
            if (JS_IsException(s))
                return s;
            if (JS_IsUndefined(s))
                s = JS_ToString(c, argv[i]);
        } else {
            s = JS_ToString(c, argv[i]);
        }
        if (JS_IsException(s))
            return s;
        size_t n;
        const char *p = JS_ToCStringLen(c, &n, s);
        JS_FreeValue(c, s);
        if (!p)
            return JS_EXCEPTION;
        if (i && len < LINE_MAX_BYTES)
            line[len++] = ' ';
        size_t k = n > LINE_MAX_BYTES - len ? LINE_MAX_BYTES - len : n;
        while (k > 0 && k < n && ((unsigned char)p[k] & 0xC0) == 0x80) /* cut on a UTF-8 boundary */
            k--;
        memcpy(line + len, p, k);
        len += k;
        JS_FreeCString(c, p);
    }
    bb_log(line, (int32_t)len);
    return JS_UNDEFINED;
}

static uint64_t splitmix64(uint64_t *x) {
    uint64_t z = (*x += 0x9E3779B97F4A7C15ull);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}
static uint64_t rotl(uint64_t x, int k) { return (x << k) | (x >> (64 - k)); }
static uint64_t xoshiro(void) {
    uint64_t r = rotl(rng[1] * 5, 7) * 9;
    uint64_t t = rng[1] << 17;
    rng[2] ^= rng[0];
    rng[3] ^= rng[1];
    rng[1] ^= rng[2];
    rng[0] ^= rng[3];
    rng[2] ^= t;
    rng[3] = rotl(rng[3], 45);
    return r;
}

/* Math.random: xoshiro256** seeded by splitmix64 from game.seed; 53 random bits in [0, 1). */
static JSValue js_random(JSContext *c, JSValueConst this_val, int argc, JSValueConst *argv) {
    return JS_NewFloat64(c, (double)(xoshiro() >> 11) * 0x1.0p-53);
}

static int on_interrupt(JSContext *c, void *opaque) {
    if (bb_fuel() < soft_floor) {
        interrupted = 1;
        return 1;
    }
    return 0;
}

/* ---- exports ---- */

/* A new VM. `seed` is game.seed (53 bits); it seeds Math.random. `stack_limit`: bytes of C stack QuickJS may use. */
__attribute__((export_name("bb_init"))) int32_t bb_init(int64_t seed, int32_t stack_limit) {
    rt = JS_NewRuntime();
    if (!rt)
        return -1;
    JS_SetMemoryLimit(rt, MEM_LIMIT);
    JS_SetMaxStackSize(rt, (size_t)stack_limit);
    JS_SetInterruptHandler(rt, on_interrupt, NULL);
    ctx = JS_NewContext(rt);
    if (!ctx)
        return -2;
    uint64_t s = (uint64_t)seed;
    for (int i = 0; i < 4; i++)
        rng[i] = splitmix64(&s);
    input = JS_UNDEFINED;

    JSValue g = JS_GetGlobalObject(ctx);
    JSValue console = JS_NewObject(ctx);
    JS_SetPropertyStr(ctx, console, "log", JS_NewCFunction(ctx, js_log, "log", 1));
    JS_SetPropertyStr(ctx, console, "info", JS_NewCFunction(ctx, js_log, "info", 1));
    JS_SetPropertyStr(ctx, console, "warn", JS_NewCFunction(ctx, js_log, "warn", 1));
    JS_SetPropertyStr(ctx, console, "error", JS_NewCFunction(ctx, js_log, "error", 1));
    JS_SetPropertyStr(ctx, g, "console", console);
    JSValue math = JS_GetPropertyStr(ctx, g, "Math");
    JS_SetPropertyStr(ctx, math, "random", JS_NewCFunction(ctx, js_random, "random", 0));
    JS_FreeValue(ctx, math);
    JS_FreeValue(ctx, g);
    return 0;
}

static void begin(int64_t floor) {
    out_len = 0;
    out_full = 0;
    interrupted = 0;
    soft_floor = floor;
}

static int32_t finish(void) {
    soft_floor = INT64_MIN;
    if (out_full) {
        out_len = 0;
        out_full = 0;
        puts_("{\"st\":\"error\",\"err\":\"the answer was too long\"}");
    }
    return out_len;
}

static void put_status_error(void) {
    puts_(interrupted ? "{\"st\":\"soft\"" : "{\"st\":\"error\"");
    put_error();
    puts_("}");
}

/* Runs the script's top level (buf holds `len` bytes of tank.js). */
__attribute__((export_name("bb_load"))) int32_t bb_load(int32_t len, int64_t floor) {
    begin(floor);
    buf[len] = 0;
    JSValue r = JS_Eval(ctx, buf, (size_t)len, "tank.js", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(r)) {
        put_status_error();
    } else {
        puts_("{\"st\":\"ok\"}");
    }
    JS_FreeValue(ctx, r);
    return finish();
}

/* Parses the input (buf holds `len` bytes of JSON) into the value the next call gets. Not the script's work. */
__attribute__((export_name("bb_input"))) int32_t bb_input(int32_t len) {
    begin(INT64_MIN);
    buf[len] = 0;
    JS_FreeValue(ctx, input);
    input = JS_ParseJSON(ctx, buf, (size_t)len, "<input>");
    if (JS_IsException(input)) {
        JS_FreeValue(ctx, JS_GetException(ctx));
        input = JS_UNDEFINED;
        return -1;
    }
    return 0;
}

/* Calls setup (which = 0) or tick (which = 1) with the input, runs the jobs it queued, and writes the answer. */
__attribute__((export_name("bb_call"))) int32_t bb_call(int32_t which, int64_t floor) {
    begin(floor);
    const char *name = which ? "tick" : "setup";
    JSValue g = JS_GetGlobalObject(ctx);
    JSValue f = JS_GetPropertyStr(ctx, g, name);
    JS_FreeValue(ctx, g);
    if (JS_IsException(f)) {
        put_status_error();
        return finish();
    }
    if (!JS_IsFunction(ctx, f)) {
        if (which == 0 && JS_IsUndefined(f)) {
            puts_("{\"st\":\"ok\"}");
        } else {
            puts_("{\"st\":\"error\",\"err\":");
            const char *m = which ? "tick is not a function: tank.js must define function tick(view)"
                                  : "setup is not a function";
            put_str(m, strlen(m), 200);
            puts_("}");
        }
        JS_FreeValue(ctx, f);
        return finish();
    }
    JSValue arg = JS_DupValue(ctx, input);
    JSValue r = JS_Call(ctx, f, JS_UNDEFINED, 1, (JSValueConst *)&arg);
    JS_FreeValue(ctx, arg);
    JS_FreeValue(ctx, f);
    if (JS_IsException(r)) {
        put_status_error();
        return finish();
    }
    /* the jobs it queued (promise callbacks) run now, inside its budget */
    for (;;) {
        JSContext *c1;
        int k = JS_ExecutePendingJob(rt, &c1);
        if (k == 0)
            break;
        if (bb_fuel() < soft_floor) { /* many tiny jobs poll the interrupt handler too rarely */
            interrupted = 1;
            JS_FreeValue(ctx, r);
            puts_("{\"st\":\"soft\",\"err\":\"out of ops\"}");
            return finish();
        }
        if (k < 0) {
            JS_FreeValue(ctx, r);
            put_status_error();
            return finish();
        }
    }
    puts_("{\"st\":\"ok\"");
    if (which == 1) {
        if (JS_IsObject(r) && !JS_IsArray(r) && !JS_IsFunction(ctx, r)) {
            if (JS_IsPromise(r)) {
                puts_(",\"ret\":\"promise\"");
            } else if (put_orders(r) < 0) {
                out_len = 0;
                put_status_error();
                JS_FreeValue(ctx, r);
                return finish();
            }
        } else if (!JS_IsUndefined(r) && !JS_IsNull(r)) {
            puts_(",\"ret\":");
            put_str(type_name(r), strlen(type_name(r)), 32);
        }
    }
    puts_("}");
    JS_FreeValue(ctx, r);
    return finish();
}
