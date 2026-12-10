# Radio Client 26.2: Rust browser rewrite

Target: the Eaglercraft 26.2 Radio client. The Starling 1.21.11 work and the original Java/TeaVM Radio deployment are separate.

See [the playability and release gates](docs/rewrite-roadmap.md) for remaining work.

## Current milestone

The browser preview is a standalone Rust/Wasm voxel fixture, not Minecraft gameplay. Rust owns sparse world storage, visible-face meshing, geometry and first-person camera state. CI tests native Rust, packages the Wasm modules and checks a rendered scene and movement in Chromium with software WebGL2. The preview has no runtime dependency on the Java engine. That claim applies only to the isolated preview, not the full Radio replacement.

The local test fixture also sends Java 26.2 protocol-776 status and ping messages through a loopback WebSocket. It reads split status/pong frames, checks the signed 64-bit nonce, and rejects unsolicited packets. This does not establish Eaglercraft transport or any real server compatibility.

A WebGPU renderer is implemented with WebGL2 fallback; hardware WebGPU is unverified. Use \`npm run test:webgpu\` on a WebGPU-capable Chromium host.

Chromium also exercises protocol 776 login and configuration over local synthetic WebSockets, either as a raw test stream or through a Wisp v1 fixture. The Wisp fixture checks zero-credit startup, negotiated compression, client settings and dimension metadata, then provides an absolute synthetic Play spawn and checks the teleport acknowledgement. The browser tests also verify that a chunk packet from the loopback peer draws a grass floor and stone wall, then keyboard movement stops at that wall. A sustained Wisp fixture keeps the socket open while the browser sends movement and collision flags, replies to Play keepalives, unloads and reloads the column, and repeats from a fresh browser connection. The same fixture verifies chunk-batch acknowledgements and a creative-mode click: the peer receives the dig and swing, sends single and packed changes, and browser collision lets the camera cross the resulting opening. These checks run against a controlled synthetic server, not a playable real server. Chunk and standalone block/sky light are validated and affect preview face brightness. The fixture verifies visible darkening, server-synced simple hotbar stacks and slot selection, and declines an optional resource pack without a download. A bounded remote entity snapshot now renders an original proxy, follows server movement, and can receive a browser-targeted 26.2 interaction; the synthetic peer verifies attack and then removes the proxy without simulating damage. Bundled entity updates become visible only after the closing delimiter. The preview shows server health/food/XP/mode and executes original synthesized cues through Web Audio only after an explicit click, not the original asset sounds.

Radio's [checked-in deployment artifact](https://github.com/Alastor-Hartfelt/radio-client/blob/6db624363f11ea7dcbdeae77cedb5d516255798b/docs/26.2-source-build.md#L67-L77) has separate transports: [Wispcraft's Wisp v1 Java TCP route](https://github.com/MercuryWorkshop/wispcraft/blob/64077e47dcb7dac3295cd4c5aa72a2750c5b2a4b/src/connection/epoxy.ts#L18-L35) and regular EaglerX over the [native WebSocket](https://github.com/Alastor-Hartfelt/radio-client/blob/6db624363f11ea7dcbdeae77cedb5d516255798b/build.py#L212-L225). The raw relay remains a test adapter, not evidence of either production route. Direct EaglerX uses its own message framing. The independent v5 no-auth loopback now advances through unframed Configuration, Play spawn, and a rendered terrain column. It rejects TCP-prefixed and coalesced Java packets and handles bounded opaque Eagler addon sidebands without acting on them. The one-column capture closes before local keyboard collision. A separate sustained browser fixture sends movement and collision flags on the open socket, answers signed keepalives, unloads and reloads terrain, and joins again after a normal close. The normal CI tests use synthetic peers. A separate [authorized loopback run through a real Direct EaglerX proxy](docs/real-server-validation.md#independent-direct-eaglerx-first-column) rendered the first Java 26.2 terrain column. A real Direct run held its rendered world and answered Play traffic for five minutes. A fresh connection after a five-second pause rendered new terrain, though the first proxy close was still abnormal. A separate [one-shot Direct Creative witness](docs/real-server-validation.md#direct-eaglerx-one-shot-creative-passage) verified one server-authoritative stone break and passage on the same socket. Original-client negotiation and account authentication remain unverified. The Wisp probe contacts only loopback and requests a fixed synthetic destination.


### Browser capabilities

The WebGL2 loopback branch exercises real Chromium pixels and an explicitly armed
menu-0 swap. The displayed hotbar does not change until a newer authoritative
full snapshot arrives; a foreign screen disables the action. This is not general
inventory or crafting compatibility.

A separate direct loopback placement mode adds a cyan target outline only for
verified supported held blocks and an adjacent, loaded air cell clear of the
player. A Use Item On request does not change terrain or inventory. Chromium
checks literal outgoing request and swing, a server-provided block and stack
update, and a second acknowledgement-only case that leaves the scene unchanged.
The opt-in Direct creative placement witness also uses held stone slab item
311 on the top of a verified full block. A dry bottom slab, its removal, and
replacement appear only after server block updates. The trusted three-action
loop uses separate acknowledgements and preserves the server's held count.
Side placement, merging, fluid replacement, and optimistic state changes
remain outside this path. This is not general placement, public-server
confirmation, or block-state parity.

The synthetic crafting table preview requests one fill for the fixture's oak
planks recipe. Only a newer authoritative full menu snapshot unlocks its
read-only output. Chromium rejects scripted or duplicate clicks, distinguishes
an empty rejection, and hides the result on close. The original mode
remains fill-only. A separate local Direct mode enables one trusted pickup
of four oak planks, and shows the carried stack only after a newer full
server snapshot proves the result, input, cursor, and other slots. Partial
and same-revision updates cannot confirm it. This does not implement general
recipe-book support, arbitrary inventory clicks, or live-server crafting.

Terrain vertices are cached by authoritative terrain and lighting revisions.
Entity-only and placement-marker changes reuse that terrain mesh, although the
preview still uploads the combined vertex buffer. A separate synthetic entity
probe checks interpolated positions, immediate teleports and removals.
Targeting continues to use authoritative positions. Neither hardware frame-rate
improvements nor real-server animation compatibility have been measured.

The direct Play probe can also upload and replace its mesh through a WebGPU
backend, including clearing the canvas when a chunk unloads. Pinned CI checks the
Rust/Wasm callback handoff, JavaScript device lifecycle with a mock, and startup
fallback to real WebGL2. That does **not** verify native WebGPU pixels. Run
`npm run test:webgpu` on a compatible Chromium host to require actual WebGPU
rendering. A device lost after startup needs a reload; no mid-session migration
is claimed.

A separate loopback mode applies fixed-step vertical motion and the actual
ground flag. Chromium verifies Space rises, descends and lands, and a low
ceiling limits the jump. The no-repeat and unloaded-terrain gates are tested in
Rust. This is not vanilla movement, fall damage or step-up compatibility.

A separate opt-in touch Play probe adds large movement and jump controls.
Android-emulated Chromium checks trusted finger holds, release before a wall,
and jump/landing through the same Rust movement path. Horizontal movement
stops conservatively at unloaded or unsupported positions without claiming
a solid impact. Hardware testing and gameplay parity are still pending.

Opt-in placeholder terrain preserves valid but unverified 26.2 IDs as explicit
magenta full-solid blocks. Chromium verifies visible placeholder pixels,
collision and removal by a server-provided air update. Normal previews still
reject unverified states; placeholder shape is intentionally conservative, not
a match for unsupported real blocks.

## Build and test the preview

From `rust-client`, with Rust, Node and Python installed:

```sh
rustup target add wasm32-unknown-unknown
cargo test --locked
# Install the exact wasm-bindgen-cli version listed for wasm-bindgen in Cargo.lock.
bash scripts/package-browser.sh
npm ci --ignore-scripts
npx playwright install chromium
npm run test:browser
python3 -m http.server 8080 --directory site
```

Open http://localhost:8080/. The package is ordinary static HTML, JS and Wasm. It is suitable for a separate static preview, not a Vercel production deployment. The Rust workflow uploads a preview artifact; it does not publish Pages or move the production alias.

### Optional combined local Play test

The package also includes a separate `local-play.html` test page. It waits
for a trusted Join click and only works with the disposable Direct test
harness at the same numeric loopback origin. It does not accept a custom
server address or account. Run `node tests/combined-local-play-fixture.mjs`
with the packaged browser artifacts to exercise it; a static file server
alone does not provide the WebSocket fixture.

One browser session shows rendered terrain, verified player movement,
literal system text and read-only inventory together. Each piece must be
observed before the session can finish successfully; a same-page rejoin
starts with fresh state. It neither sends chat nor modifies inventory or
terrain. This is an integrated synthetic preview, not real-server support.
The normal `index.html` does not load these optional page assets.

Local Play tries the packaged WebGPU renderer before connecting. If setup
cannot finish, it uses WebGL2 without dialing twice. If a running WebGPU
device stops, click Join again to retry on WebGL2; it never reconnects on
its own. The test harness reports the selected backend. Normal Chromium
CI checks real WebGL2 pixels, an intentionally rejected GPU setup, and
a WebGPU lifecycle mock driven by actual Rust mesh uploads. Its separate
`--webgpu` mode tests the actual production renderer when supported or
verifies fallback when the browser cannot submit a WebGPU frame. A
fallback pass is not a WebGPU pixel pass or a hardware performance result.
On a capable machine, use `node tests/combined-local-play-fixture.mjs --require-real-webgpu`
to require an actual rendered WebGPU frame, reject fallback as a pass, and
exercise device loss and manual WebGL2 recovery.

### Optional local crafting test
The standalone `local-craft.html` page is separate from read-only Local Play
and requires its numeric loopback Direct harness. In desktop Chromium, aim
at the table and right-click; the authoritative crafting menu allows one
recipe fill and one server-confirmed pickup of four oak planks. It has no
server address field, no account sign-in, and no real-server claim.

Run `node tests/local-craft-table-fixture.mjs --menu-id=1` or
`node tests/local-craft-table-fixture.mjs --menu-id=100` after packaging to
exercise separate stock menu-ID endpoints. Omitting the argument runs the
fixture with ID 2.

### Optional local door test

`local-door.html` uses one fixed numeric loopback address and the local
Direct 26.2 test peer. It never takes a server address or account. An empty
server-confirmed selected slot and one deliberate aim-and-use action let
you try the test oak door. After the peer opens both halves, move forward
again. The chat and hotbar in this test are read-only.

Use a mouse drag and right-click on desktop. If the browser reports both
touch input and a coarse pointer, drag the canvas with a finger to aim and
tap **Use door**. After the pair opens, make a fresh press on the up arrow.
The touch controls sit below the canvas without covering chat or inventory.
Chromium's emulated touchscreen is not proof of physical-device compatibility.

### Grounded half-block movement test

The opt-in Direct test walks onto a supported dry bottom oak or stone slab
without jumping. The previous feet position must have verified loaded
support, and the raised path and landing must be clear. The first raised
position is sent as grounded on the same browser frame. Other previews
retain their existing movement behavior. This does not implement stairs,
wet slabs, ordinary step-height attributes, sprinting, or vanilla prediction.

After packaging, run `node tests/direct-step-fixture.mjs slab`. The
`legacy`, `top`, `cube`, `ceiling` and `unloaded` cases verify that
neither unsupported obstacles nor missing terrain appear climbable.

### Dry straight oak stair coverage

The strict 26.2 preview recognizes dry straight oak stairs in all four
facings and both halves. Their two-part shape determines collision and
targeting. The renderer draws the outside faces with an original oak-colored
swatch, not Mojang textures. Corner stairs, waterlogged stairs, placement
and automatic movement remain outside this passive slice.

After packaging, run `node tests/direct-oak-stair-fixture.mjs` to check the
south-facing top and east-facing bottom variants through actual Chromium
pixels, targets and collision on the local Direct fixture. This does not
verify real-server compatibility or hardware WebGPU.

### Grounded straight oak stair ascent test

A separate Direct test allows grounded walking in the rising cardinal
direction of a verified dry bottom straight oak stair. Each of the two
half-block rises requires a loaded, unobstructed path and is reported as a
separate grounded movement. The test then continues onto the adjacent
plateau without jumping or a server position correction. The existing slab
test still has its own isolated behavior.

Run `node tests/direct-oak-stair-ascent-fixture.mjs stair` after packaging.
The `legacy`, `cube`, `ceiling` and `backward` cases are negative
controls. In the `--bundled` case, the terrain affects movement only after
its server bundle closes. This is not general stair prediction or real
server compatibility proof.

### Repeated survival mining test

A separate Direct fixture can mine two stones with an ordinary wooden or
stone pickaxe. After a tool-backed finish, another fresh press requires a
newer server update for the same selected pickaxe showing exactly one point
of wear. An acknowledgement, another hotbar slot, or a stale inventory
snapshot does not unlock it. A contact held while that update arrives does
not replay. Changing and restoring the active tool's wear inside one
bundle still interrupts the active attempt.

Try `node tests/direct-durability-mining-fixture.mjs` after packaging; add
`--interrupt` to exercise the bundled interruption. This opt-in synthetic
route writes no inventory changes, predicts no drops, and does not establish
survival mining parity on a real server.

### Cave terrain and repeated lighting checks

Strict 26.2 terrain recognizes ordinary moss block, rooted dirt, and
dripstone block as opaque cubes. The full-height synthetic cave check proves
their distinct original swatches, solid collision, and movement after a
server-confirmed opening. Pointed dripstone and mud still require different
shape handling. This is not full lush-cave or dripstone-biome coverage.

An identical validated light receipt advances the session's receipt
revision without forcing a mesh upload. In a four-column Chromium fixture,
a repeat previously uploaded 470,016 bytes. The fixed path has no upload or
pixel change for six repeats; a real light change still updates the affected
column and framebuffer. These are measured fixture bytes, not a device FPS
or memory benchmark.

### Reading build-size and startup measurements

Run `node scripts/report-preview-size.mjs` after packaging, or open the Rust CI job summary. The report counts startup files the browser actually needs, not TypeScript declarations or the artifact ZIP. It lists forced WebGL2 and the additional WebGPU-attempt cost separately. Gzip sizes are estimates, not measured network transfer.

The Chromium smoke prints one navigation-to-ready sample for the isolated software-rendered fixture. It is useful for spotting large shifts on the same setup, not a real-world startup, FPS, or memory benchmark. Proper device measurements still need a representative world, hardware renderer, controlled cache settings, and multiple samples. When the verified terrain and light revision, prefix size, and buffer capacity still match, WebGL2 uploads only the dynamic mesh tail. Changed terrain and capacity growth still require a full upload. The browser fixture counts actual GL transfer bytes; this does not estimate FPS. Separately, the WebGPU mock verifies 96 same-camera render submissions with 96 redundant 80-byte camera writes avoided. An actual GPU parity or performance result still needs hardware.

## Roadmap and acceptance checks

1. **Platform:** render a Rust-generated fixture, prove camera input with browser pixels, and establish repeatable isolated CI. WebGPU-first selection and fallback coverage are implemented. Android-emulated Chromium verifies fresh touch controls and state after both orderly and dropped same-canvas connections. A separate Direct loopback probe sends modern keyboard intent only for trusted changes and clears held state when focus leaves or a new session starts. A distinct Direct crouch probe keeps network feet unchanged while lowering the camera by 0.35 blocks and using the smaller verified body for both axes. It stays crouched after releasing Shift under a known low roof. This is opt-in fixture movement only, not vanilla pose authority, ledge protection, sprinting, crawling, or default transport traffic. A bounded WebGPU mock test reuses exactly sized depth buffers for repeated small viewport changes (34 allocations reduced to 2 in that fixture). A separate WebGPU mock copies only changed bytes for small meshes; larger and shared buffers keep the full path. A successful empty render releases oversized, otherwise dormant WebGPU vertex buffers. Mock WebGPU startup normalizes only the initial canvas dimensions to supported limits; later draws keep strict bounds. Hardware WebGPU, physical touch, and representative performance baselines remain to verify.
2. **Transport:** verify vanilla Java 26.2 protocol 776 packet framing against a local relay fixture, including split/combined WebSocket binary messages. Loopback Login and Configuration reach the finish acknowledgement. Wisp testing reaches sustained synthetic Play with movement and chunk updates, and direct EaglerX has its own sustained raw-WebSocket Play and fresh-join browser test. A separate packaged Chromium smoke also traverses the actual loopback Wisp adapter to a synthetic Java TCP peer. An operator-only read-only Wisp route can instead measure a bounded post-join observation and fresh reconnect on an already-authorized disposable loopback backend. It distinguishes a structurally verified Play Disconnect (reason withheld), malformed protocol, and upstream EOF, all as failures. On the pinned independent Java 26.2 Minestom fixture, it reached rendered Play, held five minutes with heartbeats, and reconnected cleanly. A separate one-shot Creative witness verified a server-confirmed stone break and walking through the opening. See the [scope and evidence](docs/real-server-validation.md#independent-java-262-evidence). Neither is a general playability test. Bounded startup-only server links, command trees, player info, supported advancement payloads and recipe displays (including tested shaped, furnace and trim forms) can be validated and discarded, without opening links or exposing player data. Verified parts of initial entity metadata and equipment packets can now pass the strict wire checks without mutating the preview. Known startup mob-effect add/remove notices are validated and discarded, without applying potion state. Verified scoreboard, team and boss-bar packet forms remain inert by default. One explicit local-only Direct fixture can show a bounded, read-only plain-text scoreboard sidebar; the shipped UI, custom score formats, team presentation and boss bars still need parity work. Known world-border deltas are validated without applying a border, warnings or animation. Bounded passenger lists are received without attaching riders or changing camera/movement. Verified block-break, block-event, level-event, projectile-power, map-item and item-cooldown packets are received without saving map content or changing cracks, velocity, timers, or gameplay. A synthetic reconnect verifies zero-threshold compression resets to a newly uncompressed session. Standalone block-entity notices validate a bounded compound and discard it; signs and interactive block entity UI are not implemented. A controlled full Minecraft or Direct EaglerX 26.2 backend, broader packet and registry coverage, and representative sustained gameplay are still required. Direct EaglerX handshake is a separate route; do not assume legacy Eagler 1.8 protocol or use Java 26.3 IDs.
3. **World and play:** The synthetic packet-to-pixels path and local collision work. Packaged Chromium now renders a synthetic chunk covering the real 26.2 Overworld’s full 24 sections (Y −64 through 319) instead of refusing anything above eight sections. Sparse empty sections and both light-padding levels are tested. This does not yet prove every encountered block or a real server join. Bounded column replacement, unload and fixture movement are implemented. Small authoritative block updates work in the fixture. Verified 26.2 stone and oak slab IDs preserve their half and wet property in the terrain cache; solid mesh, collision and crosshair targets use the correct half. Synthetic Direct Play also has tested jump and landing, authoritative placement, and localized terrain redraws. The supported thin farmland/path and snow-layer geometry is distinct from full block parity. All sixteen ordinary wool carpets preserve their exact wire state and use a full-footprint 1/16-height mesh, outline, and baseline collision box; multipart moss, natural step-up, and fabric textures are not part of this slice. One opt-in Direct loopback test shows short visual travel of a known dropped-item proxy toward a known remote collector. This does not transfer inventory, grant XP, animate arrows or orbs, or remove the proxy without a server removal. An opt-in Rotate Head loopback can turn the head of a supported tracked proxy separately from its body and clears on entity reuse. A separate read-only Direct inventory fixture reports bounded numeric counts from supported component-bearing snapshots, including the nine server-authoritative hotbar positions, and fixed armor and offhand positions, including bounded enchantment-map, repair-cost, potion-data and dyed-color receipts without private labels, applied effects, displayed item tints, or item edits. It is not the editable inventory or a production interface. The strict palette includes coal, iron, copper, gold, lapis, emerald, diamond and redstone ore in stone and deepslate. The projected units are solid cubes with original flat colors; the wire cache retains exact held IDs, including lit redstone, and this projection does not synthesize light or mining behavior. Packaged Chromium exercises iron and diamond in both substrates. Basic netherrack, soul soil, basalt and smooth basalt use verified full-block shapes and separate original swatches. Soul sand now keeps its full rendered and targetable shape with separate 14/16 collision; slowdown, basalt axis textures, and special soul-block gameplay remain unimplemented. The strict palette covers cobblestone, mossy cobblestone, four stone-brick variants, smooth stone and six additional plank/log/wood species as opaque cubes. Their collision and visual bounds were checked independently against the pinned 26.2 behavior and client models; the flat swatches do not reproduce axis textures or wood mechanics. The eighteen verified clear, tinted and stained glass blocks have original see-through frame proxies in the preview, with independent full-cube targeting and collision. Chromium can see opaque terrain through the center while the aim still selects glass. The 126 verified dry states of nine ordinary leaf families likewise retain exact raw IDs and full physical bounds, while original sparse cutout geometry reveals the terrain behind them. Dry short grass, fern, dead bush, dandelion, poppy, blue orchid and cornflower use original crossed geometry and do not block walking. Ground growth keeps its exact static target; flower targets follow the verified 26.2 position-based offset. All sixteen pure-water states now retain exact wire identity, skip solid collision and ordinary block targeting, and show a bounded exposed top at the verified local fluid height. The original blue bands are a top-only proxy: fluid animation, sides, neighbor slopes, true translucency, swimming, buckets and waterlogging are not implemented. Wet leaves, other plants, biome tint, decay, tinted-light behavior, panes, falling-block mechanics and automatic step-up remain out of scope. Next are general block states and placement, smooth and time-dependent lighting, animated entities and metadata, complete inventory and crafting, combat rules, sound assets and animations, and stable multiplayer join. Test each through browser or server behavior. Replace legacy engine runtime dependencies as these features become usable.
4. **Radio parity:** use independently owned or licensed assets and restore Radio branding/layout, settings, modules and keybinds. Verify on desktop, Chromebook and Android with representative controls and worlds; measure startup, transfer size, frame times and memory.
5. **Release gate:** compare behavior side by side against original Radio. Keep the original branch and deployment intact. Only replace production after verification and Christopher’s approval.

Packaged Chromium supplies a synthetic Direct Respawn on the same socket,
clears the first world's pixels and controls, acknowledges the fresh absolute
pose, and draws the new terrain at reused chunk coordinates. A trusted held
key (including a browser repeat) does not resume movement until released and
pressed again. The separate native fixtures verify the stock Overworld and
Nether layouts and fresh lighting. These tests do not verify that a real
server transfers a player or that its movement remains in sync. See [dimension
load and readiness limits](docs/dimension-load-protocol-26.2.md) and the
[controlled real-server acceptance checklist](docs/real-server-validation.md).

An explicit local Direct survival test accepts a trusted held mouse press on
plain dirt or stone only with a confirmed empty hand and grounded, dry input.
Dirt can send STOP after the START acknowledgement and a 750 ms continued
hold; empty-hand stone exercises early cancellation only. Verified plain
wooden and stone pickaxes can complete ordinary dry stone after 23 or 12
continuation ticks, respectively, under the fixture's stable conditions. A
selected-tool change ends the attempt even if the original tool is restored
within one server bundle. Release or focus loss also cancels, and restoring
focus does not replay the held press. The browser never removes blocks or
changes inventory without a server update. This does not implement full
survival mining, enchantments, durability, drops, or touch controls.

The opt-in local Direct system chat and action bar show bounded printable
ASCII literal messages and literal child text. They keep the latest eight
chat lines and one replaceable bar, retire with the connection, and send no
chat or acknowledgements. Unsupported styles, interactive metadata,
translations, and signed player chat do not display. The ordinary preview
still only validates and discards these packets.

## References and license boundaries

- [Incari’s Rust browser architecture](https://github.com/incari-client/incari-client/blob/main/rust/README.md) and [pinned versions](https://github.com/incari-client/incari-client/blob/main/incari.properties): useful for shared modules and backend structure, but targets 26.3. [Incari’s license](https://github.com/incari-client/incari-client/blob/main/LICENSE) is GPL; its [Minecraft exception](https://github.com/incari-client/incari-client/blob/main/LICENSE-EXCEPTION.txt) is not an asset redistribution grant. No source copied.
- [Starling’s current license](https://github.com/Alastor-Hartfelt/starling/blob/main/LICENSE) is not treated as permissive. A [historical MIT snapshot](https://github.com/Alastor-Hartfelt/starling/blob/97dd36553a67cbd7af3038603464f7725b9efaa0/LICENSE) may be evaluated separately with its third-party notices; source from later revisions is not covered just because that snapshot is. No code imported into this milestone.
- [Java 26.2 extracted packet schemas](https://github.com/mj41/mc26-data/tree/v0.262.2) and [the o_xer relay](https://github.com/NullClock/eagler-java-relay) are references for protocol/transport verification, not substitutes for a play test.
- See [the original engine audit](../radio/ENGINE_AUDIT.md) for unresolved legacy origin and redistribution questions. Do not copy or publish legacy proprietary assets with Rust previews.

### Disposable Local Preview movement

The packaged `local-preview.html` is for the same-origin disposable adapter
described in [real-server validation](docs/real-server-validation.md#user-driven-local-direct-preview).
After pressing Join and seeing the WebGL2 world, focus the canvas and hold
W, A, S or D. Chromium devices reporting both touch points and a coarse
pointer can instead hold one of four on-screen directions while the world
is visible. The pad stops on release, cancellation, or loss of the active
canvas. This route does not edit the world, jump, aim, or change inventory.
It is not a server picker or a production deployment.

Native Creative placement and breaking have separate, tightly scoped
[real Direct witnesses](docs/real-server-validation.md). They do not enable
world edits in the read-only browser preview or substitute for general
multiplayer playability.

The separate [Survival hotbar witness](docs/real-server-validation.md#one-native-direct-survival-hotbar-selection)
verifies one native slot change through the test proxy without changing
items. It does not enable a general editable inventory.

The separate [Survival stone witness](docs/real-server-validation.md#one-native-direct-survival-stone-break-after-an-early-abort)
uses a prepared local lane to verify an early abort and one native stone
removal. It does not establish durability, drops, or full Survival parity.

The [read-only preview entity witness](docs/real-server-validation.md#native-direct-entity-lifecycle-and-scoped-visual-smoothing)
demonstrates native create, relative movement, visual smoothing and
removal without moving the camera or altering authoritative targeting.

The read-only local preview shows [literal server notices](docs/real-server-validation.md#literal-native-server-notices-in-local-preview)
below the game and clears them on Leave. It does not send chat, run
commands, or display clickable links.

On a supported touchscreen, drag on the game to look and hold the
D-pad to move. Looking alone does not send movement to the server.
See the [touch camera witness](docs/real-server-validation.md#read-only-touch-camera-look).

Open **Inventory (read-only)** below the game to see the server’s
[verified hotbar and equipment counts](docs/real-server-validation.md#read-only-authoritative-inventory-in-local-preview).
The preview waits for a complete snapshot, and inspection does not send
inventory actions.

**Enable preview sound** is optional and resets on each Join. The
[local test cue](docs/real-server-validation.md#trusted-sound-control-and-a-native-pig-cue)
uses original audio generated in the browser.

The read-only Local Preview also lets desktop users hold the left mouse
button and drag inside the canvas to look around. No pointer lock is
taken, and looking alone never sends a packet. Trusted WASD movement
follows the new heading. The owned test server has also streamed an
additional terrain column during ordinary movement; see the
[native chunk validation](docs/real-server-validation.md#native-resident-and-streamed-chunk-boundaries).

Local Preview tries WebGPU before connecting when the browser offers
it, then uses WebGL2 if setup cannot complete. If WebGPU stops during
a session, it does not reconnect automatically. Choose Join again
after the cooldown to use WebGL2. See the
[renderer verification limits](docs/real-server-validation.md#webgpu-startup-selection-and-webgl2-fallback-in-local-preview).

The fixed Local Craft test has a longer, nonrenewable window after
it draws a live world. The
[owned native crafting check](docs/real-server-validation.md#one-owned-native-crafting-table-round-trip)
verified a single controlled recipe and authoritative pickup. It
does not establish general crafting or normal upstream close.

On desktop, focus the Local Preview game canvas and tap Space for
a single jump. Held Space does not repeat the jump. See the
[owned native jump check](docs/real-server-validation.md#one-trusted-desktop-jump-in-ordinary-local-preview)
for the server-observed landing and movement limits.

On coarse-touch devices, tap the separate **Jump** button in Local
Preview. A completed single-finger tap jumps once. The
[owned touch jump check](docs/real-server-validation.md#one-coarse-touch-jump-in-android-emulated-local-preview)
used Android-emulated Chromium, not a physical device.

The separate fixed-loopback **Creative Round Trip** operator checks
one server-authoritative break, passage, return, and replacement.
It is not a general editor, and regular Local Preview and Local Play
are still read-only. See the
[owned native round-trip check](docs/real-server-validation.md#one-same-socket-creative-break-and-replacement).

**Nearby players** in Local Preview shows verified names only for
currently visible remote actors. The
[owned two-client check](docs/real-server-validation.md#two-separately-connected-native-players-and-visible-identity)
used separate offline browser and Java TCP sessions. It does not
verify account sign-in, chat, or general multiplayer compatibility.

Local Preview shows a known world name after the current terrain is
ready and rendered. The [owned Direct transfer check](docs/real-server-validation.md#native-direct-world-transfers-and-the-ready-world-label)
verified Overworld, Nether and return to Overworld on one socket.

The Local Preview vitals panel shows fresh Health, Food, and
Experience once the current world is ready and rendered.
The [owned native vitals test](docs/real-server-validation.md#native-health-food-and-experience-in-local-preview)
verified updates and recovery without enabling gameplay writes.

The separate disposable Direct Survival dirt check exercises one bare-hand
break on the owned loopback fixture. It waits for the acknowledged hold,
authoritative AIR and a current rendered opening before a fresh W can pass.
Ordinary Local Preview stays read-only.

After the scoped Dirt test proves passage, it can keep observing the same room
for up to 315 seconds and then close its local connection through trusted
Leave. The initial 15 seconds still apply until proof, and the observation
sends no further gameplay writes. The owned check verified five minutes of
post-action liveness and a read-only rejoin, not a stable release.

The separate Local Sandbox exercises more than one aimed Creative edit on a
disposable owned Direct plot. It keeps movement available while awaiting
the server, and the edit status advances only after an exact ACK, an
authoritative block update and a current draw. It is not a general server
client; ordinary Local Preview remains read-only.

The scoped Sandbox now requires a verified setup draw within 15 seconds and
allows active, bounded movement and edits until 340 seconds from Join. The
owned native check kept one interactive world live for more than five
minutes, then verified read-only return to that same edited room. This is
not general server play or a stable release.

One explicit second Join is available on the same owned Sandbox page after
trusted local Leave, complete old connection retirement and cooldown.
The native browser check retained both prior edits and accepted a fresh
edit after rejoin. Normal upstream closure is not assumed.

Local Survival Sandbox verifies two independently aimed bare-hand Dirt
holds on the owned Direct plot. Each needs the exact ACK-gated hold,
authoritative AIR and a fresh draw; movement stays distinct. Early release
retires mining in this scoped test. It is not general Survival or a release.

The [owned secure local profile](docs/real-server-validation.md#owned-read-only-httpswss-profile)
verified a read-only world through HTTPS and same-origin WSS, with native
grounded travel and stock keepalives. It is restricted to the disposable
loopback fixture: no public server picker, account login, or deployment.

A [separate static demo artifact](docs/static-preview.md) contains only the
generated terrain entry point and its three runtime assets. It excludes
the local multiplayer/operator pages and runs without a socket. The
private secure profile now also verifies an out-and-back traversal across
two resident native chunks; it is not part of that public-shaped demo.

The secure local test also verified a fourth native chunk arriving after
the player changed the stock server's view center. The static preview
verifier can separately check the exact four-file artifact and manifest
without rebuilding it.

The focused secure profile accepts either WASD or the arrow keys.
Scripted arrow events do not move it.

On touch-capable coarse-pointer browsers, the owned secure profile adds
four held directions and visual-only drag-to-look. Android-emulated
Chromium verified touch movement, contact cancellation and a real late
native column; physical-device play remains unverified.

The standalone preview can read Radio's original FPS toggle and corner
without rewriting the stored profile. See [the narrow legacy HUD
contract](docs/legacy-hud-settings.md).

The opt-in local profile picker now starts with no choice and admits
one explicitly selected, owned 26.2 test profile. It does not accept
arbitrary servers or credentials.

In the standalone preview, Mods (or focused Right Shift) opens the
small FPS settings draft. Apply lasts for this page session; Cancel
and Escape leave the imported preference unchanged.

The separate secure local Survival experiment verified two trusted Dirt
breaks over one local TLS 1.3 WSS session with the stock 26.2 fixture.
It stays confined to its disposable loopback world and is not included
in the four-file offline static preview.

An additional opt-in secure local Creative page exercised a manually
rejoined still-running test room, including fresh server-confirmed edits
after reconnect. This remains an owned fixture, not a public server client.

The standalone preview can read Radio's previous render scale and HiDPI
choice, and change them in a session-only Video Settings dialog. Opt-in Dynamic Resolution uses drawn foreground movement instead of idle frame ticks. The
[video settings note](docs/legacy-video-settings.md) explains pixel bounds
and distinguishes actual WebGL2 results from unverified hardware WebGPU.

The secure local Creative test page can now move and look using trusted
coarse touchscreen input. The owned native rejoin test passed in Android
emulation. Touch controls do not edit blocks.
