# Source this from the project scripts. Prefer a local installation and
# otherwise allow rustup on PATH to follow firmware/main/rust-toolchain.toml.
rust_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/.tools"
if [[ -x "$rust_root/cargo/bin/rustup" ]]; then
  export CARGO_HOME="$rust_root/cargo" RUSTUP_HOME="$rust_root/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
fi
unset rust_root
if [[ "$(uname -s)" == Darwin && -z "${LIBCLANG_PATH:-}" ]]; then
  clang_lib="$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain/usr/lib"
  if [[ -e "$clang_lib/libclang.dylib" ]]; then export LIBCLANG_PATH="$clang_lib"; fi
  unset clang_lib
fi
