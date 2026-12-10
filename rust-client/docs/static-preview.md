# Offline static browser preview

Build the locked Rust/Wasm package first. The regular `site/` output also
contains developer-run local operator fixtures. Do not serve or deploy that
whole directory as a public preview.

```sh
bash scripts/package-browser.sh
stage="$(mktemp -d)"
bash scripts/package-static-preview.sh "$PWD/site" "$stage/public" "$stage/manifest.json"
node tests/browser-smoke.mjs webgl2 --static-artifact "$stage/public"
```

Only these four files are in the static root:

- `index.html`
- `webgpu.js`
- `pkg/radio_rust_web.js`
- `pkg/radio_rust_web_bg.wasm`

Keep the checksum and size manifest outside that root. The test exercises
generated terrain and movement, not a public multiplayer client. Configure a
future approved test host to serve the binary as `application/wasm`, respond
with 404 to absent pages, and avoid catch-all rewrites to the demo. The static
preview does not need a relay, proxy, Java runtime, legacy builder, or
application account. Shared Wasm includes guarded fixture exports; the
standalone page does not use them.

This is a package that can be checked before any test deployment. It does not
change the current Vercel project, original Radio branch, or production.
