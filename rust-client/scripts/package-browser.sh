#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Isolated, deployable static directory. Never invokes the legacy TeaVM build.
cargo build --locked --release --target wasm32-unknown-unknown
mkdir -p site/pkg
wasm-bindgen --target web --out-dir site/pkg target/wasm32-unknown-unknown/release/radio_rust_web.wasm
cp index.html webgpu.js site/
cp local-play.html local-play.js site/
cp local-craft.html local-craft.js site/
cp local-secure-craft.html local-secure-craft.css local-secure-craft.js site/
cp local-secure-craft-storage.html local-secure-craft-recipes.html local-secure-craft-storage.js site/
cp local-door.html local-door.js site/
cp local-preview.html local-preview.js site/
cp local-creative-roundtrip.html local-creative-roundtrip.css local-creative-roundtrip.js site/
cp local-survival-dirt.html local-survival-dirt.js site/
cp local-sandbox.html local-secure-sandbox.html local-sandbox.js site/
cp local-survival-sandbox.html local-secure-survival.html local-survival-sandbox.js site/
cp local-secure-profile.html local-secure-profile.js site/

cp local-profile-select.html local-profile-select.js site/
