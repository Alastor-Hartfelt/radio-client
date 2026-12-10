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

## Verify the archive that will be uploaded

The static inspection and optional browser check also accept an already
staged public directory and its separate integrity manifest:

```sh
node scripts/verify-static-preview.mjs "$stage/public" "$stage/manifest.json"
node tests/static-preview-browser-fixture.mjs "$stage/public" "$stage/manifest.json"
```

The verifier requires the exact four regular files and compares sizes and
SHA-256 hashes against a freshly read canonical manifest. The browser
check verifies the same files again after rendering, without repackaging
or deleting the caller's artifact. The manifest records integrity, not a
signature or an attestation. This workflow does not upload or deploy
anything on its own.
