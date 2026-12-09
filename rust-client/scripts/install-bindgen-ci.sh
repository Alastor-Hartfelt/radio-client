#!/usr/bin/env bash
set -euo pipefail
VERSION="${1:?pass the exact Cargo.lock bindgen version}"
DEST="${CARGO_HOME:-$HOME/.cargo}/bin"
if command -v wasm-bindgen >/dev/null && [[ "$(wasm-bindgen --version)" == "wasm-bindgen $VERSION" ]]; then
  exit 0
fi
# Official release asset SHA256. Fall back to a source build for new lockfile versions.
if [[ "$VERSION" != 0.2.130 || "$(uname -s)-$(uname -m)" != Linux-x86_64 ]]; then
  cargo install --locked --version "$VERSION" wasm-bindgen-cli
  exit 0
fi
ASSET="wasm-bindgen-$VERSION-x86_64-unknown-linux-musl"
TEMP=$(mktemp -d)
trap 'rm -rf "$TEMP"' EXIT
curl --fail --location --silent --show-error --retry 2 --max-time 90 \
  "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$VERSION/$ASSET.tar.gz" \
  -o "$TEMP/wasm-bindgen.tgz"
echo "9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f  $TEMP/wasm-bindgen.tgz" | sha256sum -c
mkdir -p "$DEST"
tar -xzf "$TEMP/wasm-bindgen.tgz" -C "$DEST" --strip-components=1 "$ASSET/wasm-bindgen"
test "$("$DEST/wasm-bindgen" --version)" = "wasm-bindgen $VERSION"
