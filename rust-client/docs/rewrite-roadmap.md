# Radio Rust rewrite: playability gates

The target is Radio's Eaglercraft 26.2 browser build. The separate Starling
1.21.11 desktop/mobile fork and the deployed Java/TeaVM client are not this
rewrite. Work and build artifacts stay on the Rust branch.

| Gate | Current evidence | What still has to work |
| --- | --- | --- |
| Load and render | Packaged Rust/Wasm, verified native terrain and WebGL2 pixels, separate software WebGPU checks | General chunk streaming, asset parity, hardware WebGPU and measurable performance on each target |
| Connect and stay in play | Owned 26.2 Direct sessions, signed liveness, trusted grounded movement, and two serial HTTPS/WSS Creative lifetimes in a retained room | A real approved server profile, authentication, normal multiplayer negotiation, reconnect and disconnect behavior; establish Wisp separately if retained |
| Play a complete loop | Owned Creative edits on both secure lifetimes, two independently aimed basic Survival holds, and synthetic crafting/inventory witnesses | General hotbar and containers, recipes and crafting, drops/loot, place/break, damage/combat, player and mob animation, sounds, save/rejoin parity |
| Feel like Radio | Separate preview controls, read-only legacy FPS import, and session-only draft and Apply | Radio interface, branding, modules, settings and remappable controls using compatible, documented assets |
| Ship safely | [Separate four-file offline static artifact](static-preview.md) and CI checks | Test-only deployment, desktop/Chromebook/Android hardware matrix, verified useful FPS/startup/memory and payload size, then approval before production |

## Next useful slice

1. Keep the default preview offline. The independent read-only, Creative and
   Survival loopback HTTPS/WSS routes establish the transport in owned
   fixtures; none selects an arbitrary destination.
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

### Sealed local readbacks

The direct read-only HTTPS profile can show its current world label, fresh
health/food/experience, and a passive player inventory. The latter requires
both a complete player-menu snapshot and a server-selected slot. Neither the
inventory disclosure nor its rows authorize editing or slot selection. A
foreign menu removes player inventory authority, without clearing the
independent current-world vitals. Readbacks disappear on Leave or loss of
the owning rendered state. The separate profile picker does not gain these
controls, and no server address or identity is added.

### Deliberate secure rejoin

On the sealed read-only test page, a trusted Leave followed by a complete
browser-local normal close can earn one manual Rejoin on that document.
Rejoin waits for the Rust-owned cooldown and never opens a socket on its
own. An unsolicited or incomplete close cannot earn another attempt.
Both lifetimes have independent movement, current draw and inventory
authority; an old callback cannot retire a new owner. The profile picker
remains one-shot.

The owned 26.2 test checks two distinct actors in one retained world, with
grounded travel across both native columns and back, signed liveness, and
native actor retirement after each browser Leave. Actual HTTPS/WSS
Chromium sockets and rendered pixels are verified separately. This does
not establish authentication or compatibility with an unapproved server,
nor does local close code 1000 prove an upstream normal close.

### Owned secure crafting slice

A separate numeric-loopback HTTPS test page can join one owned 26.2
world using the existing single-recipe crafting state machine. Rust checks
the exact HTTPS document and the original trusted Join before opening the
fixed same-origin WSS route. No server address entry, other game writes or
legacy deployment changes are part of this path.

In the pinned owned fixture, real Chromium WebGL2 rendered the table and
one trusted use, recipe fill and output pickup advanced native menu
revisions 1, 2 and 3. The final server-authoritative cursor held four oak
planks; the fixture independently verified the actual inventory, cursor and
unchanged terrain. Signed keepalives before and after the pickup matched.
The backend supplies one recipe rule over native 26.2 inventory handlers.
This is not general crafting support, proof of a normal upstream close,
or permission to contact a public server.

### Owned crafting-to-storage loop

The separate secure storage profile adds one deliberate Store action. A
trusted button can request it only after a complete current menu confirms
the pickup and a real renderer still owns that scene. The candidate sends a
primary click for one known empty inventory slot; it does not change the
displayed inventory on the request. Only a newer complete snapshot in the
same menu with the exact slot/cursor delta confirms storage.

A real pinned owned 26.2 fixture and Chromium over HTTPS/WSS verified table,
fill, pickup, then storage in native menu revisions 1 through 4. The stock
inventory click handler moved four planks into the designated player slot;
the cursor was empty and all other slots, the table and terrain retained
their expected values. Signed keepalives continued after storage, and the
backend verified the result again on disconnection. The fixture still
supplies its own single recipe; this does not generalize all inventory
interactions or imply public authentication or production readiness.

### Owned crafting on coarse touch

On the secure storage profile, a coarse touch device can open the aimed
table with one dedicated 44-pixel-or-larger button. The control becomes
available only for the current owned rendered world. Synthetic, cancelled
and dragged contacts do not authorize a table request. This control does
not add any movement or other touch gameplay action.

Android-emulated Chromium used an actual captured tap and the same native
26.2 main-hand table action, recipe fill, pickup and inventory storage.
Desktop Chromium retained the right-click path and did not mount the
touch-only table button. These are controlled browser/stock fixtures, not
physical Android testing or broad touch and server compatibility.

### Close the owned crafting menu and resume

After confirmed storage, the owned crafting page can request one close of
its current menu. Rust sends the original trusted control's exact
protocol-776 close; neither a successful send nor an unrelated inventory
update closes the displayed panel. A matching server close retires old
controls. A fresh movement gesture can then move on the same socket.

A real owned 26.2 Chromium run verified the native close handler removed
the table menu and retained the planks with an empty cursor. The fixture
sent a positive matched close notice after that stock transition, then
verified fresh grounded movement and a signed heartbeat without reconnect.
Stock clients may acknowledge their own close locally; this explicit
fixture notice is not a promise about arbitrary servers or upstream
WebSocket teardown.

### Server-advertised recipe draft

The separate HTTPS loopback recipe fixture now uses the server's current
display ID for one supported oak-log recipe. The ordinary local fixture
keeps the fixed ID agreement. Native protocol-776 serialization confirmed
two distinct IDs and the removal packet. Packaged Chromium tests require
a complete book bundle to enable a trusted fill, reject a decoy, and keep
fill disabled after revocation. Storage and close keep their existing
inventory and authority gates.

This is not a general book or a public route. An independent test through
the owned EaglerX/Velocity stack must still confirm the exact native craft,
storage, menu closure, and resumed movement on the same connection.
