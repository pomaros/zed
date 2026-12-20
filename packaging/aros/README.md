# Zed for AROS

This branch builds Zed as a native AROS program for AArch64: PomAROS VM and
native AROS systems on that architecture. It uses the official Rust compiler
with the AROS target and standard library of
[pomaros/rust-aros](https://github.com/pomaros/rust-aros), and GPUI with its
AROS backend from the `aros` branch of
[pomaros/gpui](https://github.com/pomaros/gpui).

## Building

You need:

- an AROS Rust SDK installed by `toolchain/integrate.py` of rust-aros, over the
  `Developer` directory of an AROS build whose C library declares the POSIX
  interfaces this tree uses (posixc with `openpty`, `pthread_atfork`,
  `lutimes`, `getauxval`, the `termios` controls, `mmap` and `mprotect`, the
  pthread types in `sys/types.h` and the byte-order conversions of
  `endian.h`);
- the crate store built by `crates/store.py` of the same rust-aros revision.

Then, from the repository root:

```sh
AROS_RUST_SDK=/path/to/sdk-prefix AROS_CRATE_STORE=/path/to/store \
  script/aros-cargo.py build -p zed --bin zed
```

`script/aros-cargo.py` checks the SDK, writes the AROS-only Cargo
configuration to `target/aros/toolchain.toml` (the `[patch]` entries of
[`aros-patches.toml`](aros-patches.toml), resolved in the store), pins the
patched crates in the AROS lockfile, [`Cargo.lock`](Cargo.lock) in this
directory, and runs the SDK's Cargo. The root `Cargo.lock` serves the other
platforms and is not touched.

Zed takes GPUI from the GPUI repository at a pinned revision. The AROS build
replaces it with the same revision plus the AROS commits, among them the
backend `crates/gpui_aros`: branch `aros` of pomaros/gpui, pinned by commit in
`aros-patches.toml`. wgpu is replaced the same way by branch `aros-31` of
[pomaros/wgpu](https://github.com/pomaros/wgpu). To change the backend, commit
in the fork, push, and move the revision in `aros-patches.toml`. When Zed
moves its GPUI revision, rebase the fork's branch onto it first.

## Running

Zed needs a large stack and asks the C start-up for a 16 MB one, from a shell
and from Workbench alike. It writes its log to the log file, not to the console it was started
from. Paths are AROS paths (`Work:projects/zed`), and `file://` URLs carry them
as `file:///Work%3Aprojects/zed`.

The terminal and tasks run the AmigaDOS Shell, by the bare name `Shell`
unless `SHELL` names another: the terminal starts it with no arguments on a
pseudo-terminal, and a task runs as `Shell -c LINE`, its words quoted the
AmigaDOS way. Key bindings are those of Linux (`ctrl-…`), shown in that
style; the Amiga keys are the `platform` modifier.

Extensions and wasm grammars run on wasmtime without signals: wasm memory
accesses are bounds-checked in the generated code, and a trap is a return
to the host, not a signal.

## What AROS does not have yet

These parts of Zed are left out or report themselves unavailable:

- language servers, unless `ZED_AROS_LSP_ADDR` names a TCP endpoint where a
  server runs on another machine;
- updates: Zed for AROS comes from the AROS distribution and does not update
  itself;
- collaboration and calls (no WebRTC);
- the legacy Rules Library, an LMDB file that needs shared file mapping;
- native file change notifications: the file watcher polls.

## Native GPU build

The AROS GPU integration uses native Intuition handles and the GLES backend
through egl.library. A hardware build selects `--features aros-native-gpu`
and provides `AROS_EGL_LIB_DIR` if the managed Rust SDK's C library directory
has no native libEGL.a entry stubs. The AROS-only patch inventory pins both
public PomAROS graphics forks. Other platforms keep their own dependencies.

The feature refuses software adapters instead of claiming hardware rendering.
The software build remains available for VM work. Native GPUI scene verification
and the full editor scenario are distinct; enabling the feature is not evidence
that the editor workflow has passed.
