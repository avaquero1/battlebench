#!/usr/bin/env bash
# Builds sandbox/quickjs.wasm: QuickJS-ng + sandbox/guest.c for wasm32-wasip1, with the pinned wasi-sdk.
# The .wasm is committed (the Rust build embeds it), so only run this to change the guest. Same inputs, same bytes:
# `sandbox/build.sh --check` rebuilds into a temp file and compares the hash with the committed one.
# Downloads go to .toolchain/ (git-ignored), each checked against its pinned SHA-256. See sandbox.md.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
tc="$here/.toolchain"
QJS_VER=0.18.0
QJS_SHA=28bcd89aa3683fd2a946537e5ce3f11cc46b5cbf3383c7561aaef3df5ff9f1dd
SDK_VER=34
SDK_SHA=b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4
LIBC_SHA=21bc47f96cf0eb535e532697dce4cdfdbc91f59223bdc00d8495d191888c5fe8 # wasi-libc at the tag wasi-sdk-34 uses
CMAKE="uvx --from cmake==3.31.6 cmake" # only to build wasi-libc once; from PyPI

fetch() { # url file sha
  local f="$tc/dl/$2"
  if [ ! -f "$f" ]; then mkdir -p "$tc/dl"; curl -sSL -o "$f.part" "$1" && mv "$f.part" "$f"; fi
  echo "$3  $f" | sha256sum -c --quiet - || { echo "bad hash: $f" >&2; exit 1; }
}
fetch "https://github.com/quickjs-ng/quickjs/archive/refs/tags/v$QJS_VER.tar.gz" "quickjs-ng-v$QJS_VER.tar.gz" "$QJS_SHA"
fetch "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-$SDK_VER/wasi-sdk-$SDK_VER.0-x86_64-linux.tar.gz" \
  "wasi-sdk-$SDK_VER.0-x86_64-linux.tar.gz" "$SDK_SHA"
fetch "https://github.com/WebAssembly/wasi-libc/archive/refs/tags/wasi-sdk-$SDK_VER.tar.gz" "wasi-libc-wasi-sdk-$SDK_VER.tar.gz" "$LIBC_SHA"
sdk="$tc/wasi-sdk-$SDK_VER.0-x86_64-linux"
qjs="$tc/src/quickjs-$QJS_VER"
[ -d "$sdk" ] || tar xzf "$tc/dl/wasi-sdk-$SDK_VER.0-x86_64-linux.tar.gz" -C "$tc"
[ -d "$qjs" ] || { mkdir -p "$tc/src"; tar xzf "$tc/dl/quickjs-ng-v$QJS_VER.tar.gz" -C "$tc/src"; }
# wasi-sdk's own libc uses bulk-memory instructions (memory.copy/fill in printf, calloc, realloc), so libc is rebuilt
# for the MVP feature set: then no instruction moves many bytes for one op, and Wasmtime can refuse bulk memory.
sysroot="$tc/sysroot-mvp"
if [ ! -f "$sysroot/lib/wasm32-wasip1/libc.a" ]; then
  rm -rf "$tc/src/wasi-libc-wasi-sdk-$SDK_VER" "$tc/build-libc"
  tar xzf "$tc/dl/wasi-libc-wasi-sdk-$SDK_VER.tar.gz" -C "$tc/src"
  # the one patch: memcpy, memmove and memset are forced to -mbulk-memory there; drop that (the C fallback stays)
  sed -i 's/target_compile_options(${obj} PRIVATE -mbulk-memory)/# bb1: no -mbulk-memory/' \
    "$tc/src/wasi-libc-wasi-sdk-$SDK_VER/libc-top-half/CMakeLists.txt"
  $CMAKE -S "$tc/src/wasi-libc-wasi-sdk-$SDK_VER" -B "$tc/build-libc" -G Ninja -DCMAKE_C_COMPILER="$sdk/bin/clang" \
    -DCMAKE_AR="$sdk/bin/llvm-ar" -DCMAKE_INSTALL_PREFIX="$sysroot" -DTARGET_TRIPLE=wasm32-wasip1 -DBUILD_TESTS=OFF \
    -DBUILD_SHARED=OFF -DSETJMP=OFF -DCMAKE_C_FLAGS="-mcpu=mvp -mmutable-globals" >/dev/null
  $CMAKE --build "$tc/build-libc" -j 2 >/dev/null
  $CMAKE --install "$tc/build-libc" >/dev/null
fi

out="$here/sandbox/quickjs.wasm"
[ "${1:-}" = "--check" ] && out="$(mktemp --suffix=.wasm)"
strip=-Wl,--strip-all
# --debug FILE: an unstripped copy with function names, for llvm-objdump
[ "${1:-}" = "--debug" ] && { out="$2"; strip=""; }

# -mcpu=mvp: no bulk memory, so memcpy and memset are ordinary loops that pay fuel per byte moved (a single
# memory.copy would cost 1 op whatever its size). Wasmtime is set to refuse bulk-memory code (src/sandbox.rs).
# -ffile-prefix-map keeps local paths out of the binary, so the bytes don't depend on where it was built.
"$sdk/bin/clang" --target=wasm32-wasip1 --sysroot="$sysroot" -mcpu=mvp -mmutable-globals \
  -O2 -std=gnu11 -DNDEBUG -D_GNU_SOURCE -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_SIGNAL \
  -ffile-prefix-map="$tc"=. -ffile-prefix-map="$here"=. \
  -Wno-implicit-const-int-float-conversion -Wno-unused-parameter \
  -I"$qjs" \
  "$qjs/dtoa.c" "$qjs/libregexp.c" "$qjs/libunicode.c" "$qjs/quickjs.c" "$here/sandbox/guest.c" \
  -mexec-model=reactor -lwasi-emulated-process-clocks -lwasi-emulated-signal \
  -Wl,-z,stack-size=2097152 $strip -Wl,--initial-memory=4194304 \
  -o "$out"
sha256sum "$out"
if [ "${1:-}" = "--check" ]; then
  if cmp -s "$out" "$here/sandbox/quickjs.wasm"; then echo "same bytes as sandbox/quickjs.wasm"; rm -f "$out"
  else echo "DIFFERENT from sandbox/quickjs.wasm" >&2; rm -f "$out"; exit 1; fi
fi
