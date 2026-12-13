#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .tools
export CARGO_HOME="$PWD/.tools/cargo" RUSTUP_HOME="$PWD/.tools/rustup"
export PATH="$CARGO_HOME/bin:$PATH"
if [[ ! -x "$CARGO_HOME/bin/rustup" ]]; then
  case "$(uname -sm)" in
    "Darwin arm64") host=aarch64-apple-darwin ;;
    "Darwin x86_64") host=x86_64-apple-darwin ;;
    "Linux x86_64") host=x86_64-unknown-linux-gnu ;;
    "Linux aarch64") host=aarch64-unknown-linux-gnu ;;
    *) echo "Install rustup for this host first." >&2; exit 1 ;;
  esac
  (
    cd .tools
    url="https://static.rust-lang.org/rustup/dist/$host/rustup-init"
    curl --fail --silent --show-error --location "$url.sha256" -o rustup-init.sha256
    curl --fail --silent --show-error --location "$url" -o rustup-init
    if command -v sha256sum >/dev/null; then
      sha256sum --check rustup-init.sha256
    else
      shasum -a 256 -c rustup-init.sha256
    fi
    chmod +x rustup-init
    ./rustup-init -y --profile minimal --no-modify-path --default-toolchain none
  )
fi
cd firmware/main
rustup toolchain install --no-self-update
cargo fetch --locked
