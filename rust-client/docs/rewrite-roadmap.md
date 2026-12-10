# Radio Rust rewrite: playability gates

The target is Radio's Eaglercraft 26.2 browser build. The separate Starling
1.21.11 desktop/mobile fork and the deployed Java/TeaVM client are not this
rewrite. Work and build artifacts stay on the Rust branch.

| Gate | Current evidence | What still has to work |
| --- | --- | --- |
| Load and render | Packaged Rust/Wasm, verified native terrain and WebGL2 pixels, separate software WebGPU checks | General chunk streaming, asset parity, hardware WebGPU and measurable performance on each target |
| Connect and stay in play | Owned 26.2 Direct sessions, native signed keepalives, trusted grounded movement and manual reconnect | A real approved server profile, authentication, normal multiplayer negotiation, reconnect and disconnect behavior; establish Wisp separately if retained |
| Play a complete loop | Owned Creative edits plus two independently aimed basic Survival holds; exact synthetic crafting/inventory witnesses | General hotbar and containers, recipes and crafting, drops/loot, place/break, damage/combat, player and mob animation, sounds, save/rejoin parity |
| Feel like Radio | Separate preview controls and bounded HUD/readouts | Radio interface, branding, modules, settings and remappable controls using compatible, documented assets |
| Ship safely | [Separate four-file offline static artifact](static-preview.md) and CI checks | Test-only deployment, desktop/Chromebook/Android hardware matrix, verified useful FPS/startup/memory and payload size, then approval before production |

## Next useful slice

1. Keep the default preview offline. Use a fixed read-only profile to establish
   the HTTPS/WebSocket path, without enabling arbitrary destinations.
2. Define a test-only server profile and prove one full join, movement,
   chunk-boundary transition, supported normal interaction and rejoin with
   an approved 26.2 test server. Define the required stock/auth negotiation
   and licensed asset sources before broadening connectivity.
3. Back subsequent playability claims with actual browser pixels and real
   server readback, not just compiled code or a simulated packet receipt.
4. Measure and report the desktop, Chromebook and Android paths separately.
   Preserve the original deployment until the new client passes and is
   explicitly approved.

Local fixtures and CI do not establish a stable release. A test-only
deployment must not silently fall back to the original Java engine.
