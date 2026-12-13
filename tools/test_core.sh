#!/bin/bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
source "$root/tools/rust-env.sh"
if ! command -v cmake >/dev/null; then
  for candidate in "$root"/.tools/espressif/python_env/idf5.5_py*_env/bin; do
    if [[ -x "$candidate/cmake" ]]; then export PATH="$candidate:$PATH"; break; fi
  done
fi
cd "$root/firmware/main"
cargo test --locked "$@"
