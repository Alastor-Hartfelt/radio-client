# Controlled Radio 26.2 validation

Normal CI tests use independently authored peers bound to 127.0.0.1. They do not establish compatibility with an actual Minecraft world, the original Eagler client, or an Internet server.

## Choose a test route

- **Java via Wisp v1:** an owner-authorized staging server pinned to Minecraft Java 26.2 (protocol 776), or a disposable local Mojang 26.2 instance whose operator has already reviewed and accepted the license. See [26.2 release and official server download](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-2) and the [Minecraft EULA](https://www.minecraft.net/en-us/eula). For a local test, use Java 25, bind the server and Wisp relay to loopback only, and scope the relay to that exact server port. Do not expose an offline-mode server or turn Wisp into an arbitrary network proxy. Do not enable online mode merely for this first anonymous functional test.
- **Direct EaglerX:** separately validate against a permitted 26.2 EaglerX staging endpoint. First capture the original Radio client's negotiation in an isolated loopback-only browser environment. This route is not interchangeable with a Java TCP stream. Do not send Java stream frames or accept server terms on the user's behalf.

If the only available backend is Serverplex, identify and get authorization for a dedicated staging endpoint first. A 1.21.11 backend is not itself a 26.2 validation. Do not modify a production world, connector, Radio branch, or Vercel alias for testing.

## Local Wisp adapter

The default browser suite exercises the packaged Rust/Wasm probe through this
actual relay to a separate synthetic Java 776 TCP server on loopback. It
checks configuration, spawn acknowledgement, first-column pixels and clean
teardown. That covers the adapter end to end without starting Minecraft;
the synthetic peer does not establish real-world compatibility.

For an independently authorized disposable Java backend, install the existing test dependencies with `npm ci` from this directory. If it is already listening on `127.0.0.1:25565` and the test page is served on `http://127.0.0.1:8080`, start the relay separately:

```sh
node tests/local-wisp-relay.mjs --backend-port 25565 --origin-port 8080
```

Use the printed URL, including `/local-wisp-v1/`, with the existing Wisp smoke probe running in that exact test-page origin. Both the relay and the separate page server must bind to loopback. `localhost`, a file URL, a hosted preview, or another origin will not work. The adapter forwards only the browser probe's fixed `radio-fixture.invalid:25565` wire target to the configured numeric loopback port. It does not resolve DNS, authenticate players, download or start a game server, or accept terms. Stop it after the test. It is test-only and is not part of the packaged browser preview.

## Operator-run Chromium smoke

With an authorized, already-running disposable Java 26.2 instance on this
machine, package the preview and install the existing test Chromium, then run
the probe from `rust-client/`:

```sh
node tests/local-wisp-operator-smoke.mjs --backend-port 25565 --authorized-disposable-backend --mode configuration
```

For the first-column check, use `--mode terrain`. The report identifies the
served Wasm and JavaScript by SHA-256 and stops at the first failed stage.
The probe takes only a numeric port, talks to loopback, does not log in to an
account, does not start or configure Minecraft, and never accepts licensing
terms. Configuration mode stops before Play. Terrain mode stops after its
first rendered column; neither is a sustained playability test. Do not run it
against a production world or assume it proves Direct EaglerX compatibility.

The separately opted-in local Wisp observer may be used on that same authorized,
already-running disposable backend to check five minutes after rendered Play
and a fresh reconnect. Run `--mode observe` with the same numeric port and
authorization. It sends ordinary protocol replies and bounded movement, not
block, item, inventory, or entity actions. The disposable requirement still
matters: vanilla login and movement can generate chunks or persist player state
even without item interactions. The observer reports bounded evidence, does
not print packet payloads or credentials, and stops on a first failure. Testing
the observer against the synthetic TCP peer does not verify a real server. Synthetic browser tests do now cover the stock Overworld height and a fresh Java compression mode across reconnect. The stock-height fixture also verifies nonempty section lighting can render and that an out-of-range light bit fails before rendering. A
validated Java Play disconnect is a terminal failure category distinct from
malformed input or an upstream EOF; the server-supplied reason is never printed.

For a disposable fixture specifically prepared with a solid wall directly in
front of the spawn, add `--require-wall-collision` to the same observe command.
After the normal observation it attempts only a brief forward input and
requires a horizontal collision on both the browser and outbound wire, without
passing through the wall in the synthetic test. Do not use this option on a
normal spawn, and do not call it proof of server-side position agreement,
block interactions, or full playability.

The relay waits for FIN in both directions before a fresh observation. A synthetic stock-height Wisp check also verifies two distinct cached columns from one chunk batch, without equating meshing with on-screen visibility. Missing upstream FIN and a reset are failures, not clean reconnects.

The long synthetic regression is separate from ordinary CI. To use the
already-packaged browser artifacts against its own disposable synthetic peer,
run:

```sh
RADIO_TEST_OPERATOR_SOAK=1 node --test --test-name-pattern='five-minute synthetic soak' tests/local-wisp-operator-smoke.test.mjs
```

This consumes five real minutes from verified rendered Play and outbound
movement in a stock-height synthetic Overworld (24 sections), checks independent heartbeat responses, then confirms a second
fresh join. It does not accept a license, run Minecraft, or substitute for
the authorized real-world checks below.



## Integrated local Direct preview

The standalone `local-play.html` accepts a trusted Join click only on
its exact `http://127.0.0.1:<port>/local-play.html` harness address, with a
fixed same-origin WebSocket path. The page never accepts an alternative
server or authenticates an account. The test demands actual browser
terrain pixels and movement, literal server text, and a verified read-only
hotbar before a clean close counts as completed. It tests omission of each
piece separately and confirms compatible canvas reuse on rejoin without
stale panels or controls.

Local Play checks WebGPU setup before dialing. Unavailable or failed setup
can fall back to WebGL2 without a second connection. If an active WebGPU
renderer stops, the associated session ends; only a new trusted Join can
start the WebGL2 retry. A successful handshake or mocked WebGPU callback
does not demonstrate real GPU pixels. Keep results for actual WebGL2, mocked
WebGPU lifecycle, and actual WebGPU pixels separate. This remains an
independently authored synthetic peer, not the actual-server and gameplay
check below.

## Aimed crafting-table sequence

The separate `local-craft.html` harness uses its own fixed same-origin
loopback socket. It presents the single dry Crafting Table state 5310 as
a full cube with original flat colors, not Mojang textures. A trusted
desktop right-click on the resident, in-range table can send one main-hand
Use Item On (Java 26.2 `0x42`), only after authoritative player inventory
shows an empty selected slot. No swing, local menu, or optimistic
inventory change is generated. An ACK does not open anything.

After the trusted request, the first matching server Open Screen (`0x3b`)
must use crafting menu type 12 and a stock container ID in 1 through 100.
Java 26.2 cycles through this range, so the ID is bound to this one menu
lifetime, not reusable authorization. A second open, a foreign positive
menu update, or teardown retires the attempt. The older dedicated recipe
probes still require fixture container 2.

The new local page requires a fresh whole-menu snapshot for the bound ID
before recipe fill is enabled. One oak-plank pickup still needs a newer
authoritative whole-menu snapshot showing matching result, cleared inputs
and carried stack. Slot updates and cursor updates alone lack a common
transaction identifier and cannot prove acceptance. The test does not send
a Close Container packet to try to recover from a replaced menu.

When the current owner’s matching server Close Container (`0x11`) is
committed, the page removes the old menu and its cursor/result controls
without sending a Close packet. It drops held input and returns focus to
the existing canvas only if the old menu had focus. Fresh horizontal
movement on the same connection after a previously visible, authoritative
pickup completes the close-and-return check. A prior move, stale key
repeat, or late menu content is not evidence. The browser does not infer
that the old cursor became a hotbar stack.

This is a desktop WebGL2 synthetic fixture, not proof of compatibility with
a live world, arbitrary menu types, other recipes, or touch interactions.
The ordinary Rust preview and the separate read-only Local Play page are
not made into crafting clients by this test.

## Independent Java 26.2 ordering check

The [optional local Minestom test scene](../tests/minestom-interop/README.md)
runs a separate Apache-2.0 implementation of protocol 776 in an isolated
loopback namespace. Its Configuration exchange and first rendered column
were exercised through the existing Wisp operator. The server sends a
validated Chunk With Light and finishes its batch **before** the first
absolute Player Position. Radio acknowledges the batch without exposing
the scenery, and only renders after position establishes the current
dimension's camera.

Unanchored scene events share normal memory limits and are discarded on
invalid state, connection close or Respawn. A relative first position does
not qualify. Standard CI repeats those guarantees with a controlled peer,
including a real packaged Chromium frame after the late absolute position.
The independent backend is optional; it does not add a Java dependency to
the client or prove stock server, Direct EaglerX or full playability.

## Separate transport smoke from playability

Start with a configuration or first-column smoke test through the selected transport. A successful configuration proves only that the offline login and configuration exchange completed. The first-column probe closes once it can render one recognized world column; moving afterward is local and does not prove the server accepted movement. The ordinary interactive fixture has a short timeout. The separate observer can verify a longer route and reconnect, but its no-item-action scope cannot establish the full playability check below.

A pass through Wisp does not verify Direct EaglerX. Keep the two results separate and record the first unsupported packet or block state by numeric ID if a check stops. Never relax the normal protocol checks just to make a smoke result pass. A placeholder-render test, if explicitly requested, is separate from block-for-block accuracy.

## Same-socket dimension change

After the first route passes, test a normal dimension transfer only in a
disposable world prepared by its operator. Keep the socket open: verify the
destination camera and terrain, movement and server agreement once a new
input is made, and a return to the first dimension. Stale terrain, entities,
light, or held input surviving the transfer is a failure. Record any relative
first correction or readiness blocker separately rather than masking it as a
network drop. The synthetic Direct fixture uses an absolute correction and
distinct chunk layouts; the native tests cover stock layout decoding. Neither
path tests portals, vanilla load completion, or actual server agreement.

On an authorized disposable 26.2 server, distinguish chunk-batch receipt
from client readiness. For the normal compiled-terrain path, check that the
server observes one empty Player Loaded (`0x2c`) only once the player’s
section in the new world has been compiled. Then test fresh movement on
the same connection. In a log, record only whether the acknowledgement
occurred, whether it was early or repeated, and whether the server accepted
the later movement. Do not assume passing the synthetic Java and Direct
fixtures proves real-server acceptance or vanilla fallback behavior.

## Terrain scope

The strict preview recognizes dry and moist farmland states 5319–5326 and
dirt path 14815. Their opaque preview spans 15/16 of a block vertically,
with a full footprint. The source for the shape is the pinned Java 26.2
[block behavior extraction](https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/block_behaviour.json#L197);
the official client models independently agree with that extent. The
preview uses original flat colors, not copied textures. A moisture update
does not prove hydration, trampling, crop growth, or placement rules.
For snow layers 6919–6926, visual and targeting height rises from 2/16 to
16/16, while default resting collision rises from 0 to 14/16. One layer can
therefore be rendered and selected without supporting the player. The pinned
[26.2 shape table](https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/block_behaviour.json#L1188-L1190)
and [client model mapping](https://github.com/misode/mcmeta/blob/a4151022c4c3870ac75e8d3a90e5c28e81137b60/assets/minecraft/blockstates/snow.json)
agree on the visible bounds. This does not implement placement, stacking,
melting or special collision contexts. Separate, verified full-block
proxies cover compact snow and the plain, chiseled, cut and smooth sandstone
and red sandstone variants. Verified oak, spruce and birch planks, logs
and wood also use full-cube flat proxies; log and wood axes share one bark
color per species, not vanilla texture or rotation behavior. Ice, glass,
stripped logs, leaves and fluids remain outside this slice. Soul sand keeps its full outline and mesh but its separate collision box is 14/16 high. Slowdown, Soul Speed, soul fire and textures are not simulated.

## Passive oak-door boundary

The passive preview recognizes four Java 26.2 oak-door states: north
facing, left hinge, and unpowered, with closed lower/upper states
5666/5658 and open lower/upper states 5664/5656. The [pinned shape extraction](https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/block_behaviour.json)
gives each half a full-block height and a 3/16-thick panel. Closed occupies
the south edge of its cell; open occupies the west edge. The original
flat preview color does not reproduce Minecraft’s door textures.

A retained closed lower or upper panel still blocks ordinary centered
movement. Once the server updates both halves, the center path is
passable on the same connection while the open side remains solid.
The browser does not toggle the door or infer movement from an
acknowledgment, and its generic block actions cannot operate on these
verified panels or break their immediate lower support. Other orientations,
hinges, powered states and door families are outside this fixture. This
is not a test of redstone, vanilla textures, or a live server.

## One opt-in door request

The separate `local-door.html` test page can ask its exact same-origin
loopback peer to open the verified oak door. An ordinary preview retains
the passive door guard. The one-shot test requires a trusted desktop
right-click on a matching resident closed lower/upper pair, a prepared
Play position, and an authoritative empty selected hand. It sends one
main-hand Use Item On (`0x42`), with no swing or local toggle.

The acknowledgment accounts for the request, not the door state. The
preview can count passage only after both exact server block updates
have been accepted and the open pair was drawn. The earlier held
movement does not qualify: crossing requires new movement through the
center of that doorway on the same socket. The same world must also
show nonblank literal server chat or an action bar and a read-only
hotbar: the server explicitly selected an empty hand, the cursor was
empty, and another hotbar slot shows an item. The chat and inventory
surfaces send no messages, selection, or edit packets.

Closing the socket cleanly without all three checks is incomplete. The
test does not validate other door variants, actual vanilla login,
redstone, touch, or live servers.

## Survival dig acceptance boundary

The desktop-only Direct fixture checks Java 26.2 Player Action (`0x29`):
START and STOP use successive sequence values, while ABORT on release or
focus loss uses face Down and sequence 0. The fixture waits for the START
acknowledgement before counting the bounded dirt hold. Block Changed Ack
(`0x04`) only accounts for a sequence; it does not authorize local block
removal. The browser keeps the original pixels until a separate block update
changes the target. An early stone release leaves its terrain intact.

On an authorized disposable survival backend, verify a plain dirt target
with empty hands and no movement or mining modifiers. Compare accepted
start, release, and completion to visible server block updates. Keep logs to
packet identifiers and pass/fail; do not treat a completed local stopwatch
or sequence acknowledgement as server agreement.

The separate synthetic tool fixture accepts only a server-confirmed single,
component-free wooden pickaxe (item 941) or stone pickaxe (item 951) on
ordinary stone (state 1). It compares the two default 26.2 speeds after
acknowledgement while keeping the block visible until server authority.
Changing tools and restoring the original tool in the same bundle still
cancels an active attempt. Use the same dry, grounded conditions and
ordinary stone when checking a future authorized server; do not generalize
to effect-modified mining, configurable tool components, wear, drops,
empty-hand stone completion, or physical touch.

## Read-only system text preview

In the dedicated synthetic Direct route, Java 26.2 System Chat (`0x79`)
routes literal text to the chat list or action bar using its overlay bit.
Set Action Bar Text (`0x57`) reaches the same bar without an overlay byte;
a valid empty bar explicitly clears it. Ordinary sessions only check
structure. The fixture limits display to printable ASCII literals and
literal children, renders text rather than HTML, and does not open links,
interpret formatting, store messages, or send chat acknowledgements.
Unsupported text components stay inert; malformed wire still stops the
connection. Use synthetic text and check UI lifetime without recording
server message contents. This does not verify signed player chat, sending
messages, account login, or actual server presentation.

## Crafting pickup evidence boundary

The explicit local Direct pickup mode accepts only the verified oak-plank
result. Its single Click Container (`0x12`) uses the latest menu state and
checks the two affected slots and expected carried stack without showing a
prediction. A newer full server menu snapshot must prove the result and
ingredient slots are empty, the cursor contains four oak planks, and all
other menu slots are unchanged. A stale or partial update does not confirm
success, and contradictory contents retire the attempt without retry.

On a future authorized backend, a valid click may be followed by deltas or
by no correction when the server agrees with the client's hashes. Do not
treat the synthetic fixture's required full snapshot as a guarantee of
vanilla behavior. The original local recipe-fill mode never picks up its
output, and this check does not verify general inventory or crafting parity.

## Entity feedback scope

The local Direct EaglerX test opt-in can show a brief warm tint on one
recognized remote entity after a valid server hurt-animation notice. Pending
notices are tied to the observed entity's lifetime; duplicates cannot extend
the tint. Damage events and unknown or local victims do not trigger it.
This checks server-driven visual feedback, not combat, health prediction, or
parity with a live server. The shipped preview does not enable this probe.

## Play startup metadata

The 26.2 Play client can receive and discard bounded command trees, player
info updates/removals, and supported recipe synchronization forms. The
synthetic startup fixture delivers them before the first chunk and verifies
that neither commands, profiles, nor recipe contents become actions or extra
outgoing packets. Malformed known packets still stop the strict session.

A command parser outside the pinned registry and a recipe display requiring
an unsupported component value or trim decoder remain explicit errors.
The Play tests also cover an inert default spawn location, the five verified
permission announcements, recipe-book settings, finite attribute snapshots
and structurally valid system chat. None of these moves the player, grants a
permission, changes a stat, opens a link or renders chat. Other entity-event
reasons still reject. These compatibility slices do not establish a real
26.2 server join or implement the associated gameplay and UI.

## Initial entity tracking

The strict preview validates and discards bounded Equipment packets and Entity
Data fields using verified serializers. The stack receipt accepts a limited
set of component additions (damage, unbreakable, custom name and lore) and
known removal IDs. Unsupported component formats and serializers fail rather
than stripping metadata. These receipts do not change appearance, equipment,
invisibility, health, or entity identity.

The editable inventory still requires component-free stacks. A separate
Direct loopback read-only inventory can hold exact bytes for a bounded
supported menu snapshot and show numeric counts. This is not an editable
screen and cannot transmit inventory, use, or placement actions.

## Server presentation metadata

The client validates and discards bounded objective, sidebar, score/reset,
team and boss-bar packets for Java 26.2. Their nested text is checked for wire
structure only. They never populate an interface, member list or scoreboard,
execute an action, or trigger music, fog or screen darkening. The synthetic
Chromium regression compares the resulting pixels against a baseline. An
unknown mode, format or effect flag still causes a strict decoder error.

## Explicit plain-text sidebar preview

A separate synthetic Direct probe can render a read-only sidebar in normal
page flow. The standard probe and packaged home page do not mount it.
Only bounded literal titles and owner labels plus signed integer scores are
shown, using text nodes. It does not interpret HTML, chat components, teams,
custom formatting, or links, and scoreboard packets send no replies.

The fixture sorts by descending score, then a deterministic owner comparison,
hides internal owners, and caps visible rows at fifteen. Objective deletion,
specific and all-objective score removal, sidebar clearing, and disconnect
have separate lifecycles. A second regression joins again in the same page
and canvas after both a clean close and abrupt transport loss. The old input
listeners and frame scheduling stop, the last draw can remain visible, and
the next fixture starts with no inherited input or sidebar. Standalone demo
and capture-only terrain keep their existing lifetime. The same-document
test is synthetic Direct WebGL2, not hardware WebGPU or a live-server check.

The standard preview validates Rotate Head, Animate, and Take Item notices
without applying their presentation. Explicit synthetic probes can render
independent head turns for a known proxy and short visual travel of a known
dropped item. These effects do not change authoritative pose or inventory, or
remove any item without a separate server removal. The pickup regression
checks both the WebGL framebuffer and exact restoration of a same-camera
canvas baseline.

## Evidence to collect

Record the exact Rust commit, test account type (never credentials), transport and verified protocol number. Use a disposable world. Restrict logs to packet type, size, and actionable errors, not chat, cookies or credentials.

1. Join from Chromium over the intended route. Confirm configuration completion, server-confirmed spawn, visible browser pixels from chunks and discovery of new terrain as the player moves.
2. Move into a known wall and around it. Prove the server saw movement and that client and server positions agree. Break/place a permitted block in the disposable world and verify server acknowledgement, resulting geometry, collision, and a second observer or reconnect.
3. Keep the connection open for at least five minutes with actual gameplay and keepalives; verify no repeated stalls, unbounded cache growth or silent packet loss. Disconnect, join again, and confirm the edited world and fresh session state.
4. Report desktop Chromium, Chromebook and Android browser results separately. Do not infer touch controls, WebGPU, or hardware performance from one desktop test.

The first stable playable alert requires steps 1–3 passing without blocking failures. It does not imply shipping the full rewrite or authorization to deploy.

## Independent Java 26.2 evidence

The [disposable Minestom fixture](../tests/minestom-interop/README.md) is
independent of the JavaScript protocol peers. The Rust browser reached rendered
Play over Wisp on the pinned 26.2 server, observed five minutes of server
heartbeats, collided with the wall, and reconnected on a fresh socket. The
separate one-shot Creative test used the same server implementation. It
verified one trusted break after collision, the server's matching
acknowledgment and authoritative AIR update, visible terrain change, and a
fresh movement through the opening on the same socket. Next-tick server
readback verified only the intended cell changed.

Scripted clicking, early trusted clicking, secondary clicking and a number
key did not write actions in this witness. These are constrained results on
an owner-controlled fixture with one column, one profile, and no egress.
Normal CI exercises an independent synthetic TCP peer and does not install
Minestom. Neither result establishes Minecraft's full gameplay, an original
Direct EaglerX deployment, account sign-in, or a stable playable release.

The separate [read-only dimension round trip](../tests/minestom-interop/README.md#read-only-dimension-round-trip)
now also crossed Overworld → Nether → Overworld on the same real Minestom
socket. Each visit compiled the correct feet column and sent one empty
Player Loaded, then rendered distinct rock or netherrack pixels and accepted
fresh trusted movement. The server sent two absolute corrections per visit
and twice signaled reason 13 on each transfer; exact teleport replies
drained in FIFO order without duplicating readiness. Both held W repeats
were retired until release and a fresh press. The browser issued a voluntary
Wisp close and the TCP stream finished normally. This checks server-driven
instance transfers, not vanilla portals, Direct EaglerX, or full play.

## Independent Direct EaglerX first column

The packaged Rust/Wasm preview reached Play and rendered one terrain column
in Chromium through an actual EaglerXServer proxy in an isolated loopback
test. The backend was the separately pinned, independently maintained
Minestom Java 26.2 fixture. This is a distinct route from Wisp, not a raw Java
socket or a synthetic Eagler wire peer.

- [EaglerXServer v1.1.1](https://github.com/lax1dude/eaglerxserver/releases/tag/v1.1.1),
  unmodified author-distributed core JAR SHA-256
  `468cb07eb7ca466b21b439be75156d3d01579327f4c6dae5b67d471137a64208`.
  The author documents installing this binary on Velocity; its license does
  not allow treating its source or assets as redistributable project code.
- [PaperMC Velocity 4.0.0 build 6](https://fill.papermc.io/v3/projects/velocity/versions/4.0.0/builds),
  SHA-256 `4540289f48c83e305fc2f2c495a84d1f4d0b7f360830251e169dd5a208740e70`.
  Velocity added Java 26.2 support in
  [its upstream protocol change](https://github.com/PaperMC/Velocity/pull/1807).

Only the dedicated synthetic profile was admitted. There were no external
servers, game accounts, Mojang server executables, or proprietary runtime
assets in the Radio package. The empty identity hint in the old ClientHello
failed on the actual proxy. Radio sends the same canonical player name in
ClientHello and RequestLogin without sending credentials. It accepts bounded
registration and the exact empty tab notice before Play Login without enabling
channels or displaying anything. During Play it silently validates the
standard Boolean Clear Titles shape without synthesizing title UI. The
standard world handler processes the server's absolute pose and terrain.

Prepare the private test-only topology separately; the
[Minestom fixture instructions](../tests/minestom-interop/README.md#direct-eaglerx-read-only-fixture)
describe the dedicated backend profile. Use a self-contained network namespace
with only loopback and no outbound routes; keep the authorized proxy and
backend on distinct numeric loopback ports. Do not use a production proxy.
From `rust-client/` after packaging:

```sh
node tests/local-direct-operator-smoke.mjs --proxy-port 25565 --authorize-disposable-direct-backend
```

The operator does not provision or change any server, and the capture stops
after its first terrain proof. In a separate short interactive run on the
same stack, a trusted W moved the browser from z=12.5 to the front of the
prepared wall at z=9.333. Captured position reports included grounded motion
and horizontal collision before the browser closed. That was not a sustained
session or a reconnect, and neither run establishes ordinary account auth,
general gameplay, or hardware/device parity.

### Sustained Direct check and a known close failure

Against that same controlled 26.2 proxy/backend stack, the browser rendered
terrain, moved into the wall, and stayed connected for **300.517 seconds**
after the first pixel proof. It acknowledged 30 distinct Play keepalives
and sent 13 changing, grounded position reports. The backend logged the
same connection until the browser stopped. The observer sent no block,
inventory or chat writes.

The proxy did not finish the normal WebSocket close handshake. A separate
short diagnostic called the browser's native normal close on a playable
connection and observed browser close code 1006 with `wasClean=false`.
The five-minute observer therefore reported the first attempt incomplete
and did not try a second connection. This is evidence of sustained Direct
traffic, **not** clean disconnect, a successful reconnect, or a playable
release. Do not reinterpret an abnormal close as passing.

The optional two-session operator requires this same explicit controlled
topology, numeric loopback address, and authorization. It does not provision
a proxy, send gameplay actions, or relax cleanup requirements. Each
session independently needs new rendered terrain, trusted W/wall motion,
real Play keepalive replies, five real minutes, and an acknowledged normal
close.

```sh
node tests/local-direct-observe-smoke.mjs --proxy-port 25565 --authorize-disposable-direct-backend
```

## Direct EaglerX one-shot Creative passage

A separate fresh disposable Creative run on the pinned Direct stack
confirmed one narrowly authorized stone break. Trusted movement first hit the
wall. After bounded backing and a trusted primary press, the same browser
socket sent one exact start and swing and saw the matching sequence
acknowledgement and authoritative air update. The opening changed 14,756
pixels, and a fresh trusted press crossed it on that socket. Server-side
next-tick readback independently verified that only the intended cell
changed. The proxy still did not report a normal browser close.

Use the distinct
[Direct one-shot backend mode](../tests/minestom-interop/README.md#direct-eaglerx-one-shot-creative)
in the isolated loopback-only topology. This is not a general mutation tool.

```sh
node tests/local-direct-creative-break-smoke.mjs --proxy-port 25565 --authorize-one-creative-stone-break
```

In a **separate read-only run of the same packaged browser build**, the
browser stayed in rendered Direct Play for 300.510 seconds and acknowledged
30 distinct keepalives. The first session still ended with code 1006 and
`wasClean=false`. After a five-second pause, a new browser connection
reached Play and rendered its first column; the proxy independently
recorded both backend connections and their departure. This verifies a
fresh join after the observed failure. It does not make the first close
normal or count as two passing sustained observations. An immediate
rejoin in a separate short trial was rejected before login was allowed.

## User-driven local Direct preview

The separate packaged page offers Join and Leave. It starts no socket on
page load, accepts only the local adapter's fixed path, and waits for an
actual nonempty WebGL2 draw before showing the session as active. This is
the dedicated demo profile and a read-only prepared world. The tested
controls are desktop WASD. A narrow Chromium viewport kept both controls
available; touch movement and physical phones were not tested.

On a machine that already owns the disposable proxy and backend, keep
both inside the same private no-egress loopback environment, then run:

```sh
node tests/serve-local-direct-preview.mjs --authorize-disposable-preview --proxy-port=25565
```

Open its printed local page. The adapter does not start Minecraft or
accept public routes. It permits only one active socket with bounded
resources and a two-minute session cap. The preview waits five seconds after retirement before a
new trusted Join. It never reconnects for the player automatically.

In packaged Chromium the real EaglerXServer/Velocity and Minestom stack
rendered on two separate trusted joins. The first accepted real WASD and
reported grounded contact with the wall. After Leave and the cooldown,
a fresh trusted Join rendered again; both backend connections retired.
A browser acknowledgement from the **local adapter** does not certify an
upstream normal close. The separate strict Direct observer still keeps
the actual proxy's previously observed abnormal close visible.
This is not a hosted release, general server picker, account flow,
editable Creative/Survival UI, or full rewrite.

## Read-only local touchscreen pass

The existing fixed local Direct preview now offers a four-direction touch
pad once its current world has rendered. Both a real touch-point capability
and a coarse pointer are required. In packaged Chromium at an emulated
390 × 760 mobile viewport, a genuine browser touch held a direction,
produced grounded position updates at the wall through the independent
EaglerXServer/Velocity → Minestom stack, and cleared on cancellation.
Programmatic touch did not move the avatar. Leaving and a second explicit
Join rendered a fresh session on a second socket; no editing, chat,
inventory writes, or automatic reconnect were observed.

The portable protocol fixture separately observes focus-loss retirement,
the absence of a touch pad on either single capability, and layout,
read-only transport, and reconnect behavior. These tests are not physical
Android or Chromebook results. They do not certify authentication,
general gameplay, or the upstream proxy's normal close behavior.

## One native Direct Creative stone placement

The separate exact loopback operator loaded a prepared Creative lane and
waited for the server's full player menu and selected slot zero containing
one stone. The only permitted mutation was one trusted secondary mouse
click on the [8,0,8] stone support's upper face. The normal server
placement path was allowed to run. Its next-tick census checked all 98,304
cells of the bounded prepared chunk and found exactly one AIR → STONE at
[8,1,8]. The fixture did not write the placed block on the server's behalf.

Packaged Chromium observed one main-hand placement request, one swing, the
matching action acknowledgement, and the exact raw stone update on the same
socket. The obstruction changed 7,580 pixels at the unchanged camera,
and a new trusted forward hold produced a grounded collision with the
filled opening. The synthetic test separately proved that an inventory
snapshot without explicit selection, a synthetic click, the wrong button,
and an acknowledgement without the authority update never count as
placement. This does not verify general block placement, Survival,
editable multiplayer preview, authenticated access, or physical devices.

The native Direct socket again did not close normally. A separate
two-leg test on the same owned proxy found normal browser-to-local-adapter
close events in both sessions, but the upstream leg ended twice without a
normal close frame before the adapter's own timeout. A synthetic control
distinguished a proper upstream 1000 response from an ending without a
close frame. The local Leave result must not certify upstream shutdown.

## One native Direct Survival hotbar selection

On the separate exact numeric-loopback operator, the independent Survival
server seeded one stone pickaxe in slot 1 and one wooden pickaxe in slot
2. Stock spawn reported the initial selected slot. The Rust client required
the full authoritative two-tool inventory and accepted one fresh trusted
Digit2 press. The normal server handler selected the slot. A next-tick
observer verified the native selected index and main-hand tool, compared
all 46 menu slots and the empty cursor with the baseline, then published
the independently checked selected index to the client. The fixture did
not perform the selection or write the inventory for the player.

Packaged Chromium observed exactly one selection request, one matching
readback, unchanged displayed item counts, and three subsequent grounded
position updates on the same socket. The synthetic peer separately held
back confirmation and sent the old selection, demonstrating that neither
a key press nor the old state makes slot 2 display as selected. Repeated,
untrusted, out-of-focus and other keys could not emit selection requests.
The server's readback packet is an explicit fixture publication, not
evidence that arbitrary servers echo a held-slot change. The wrapper
again did not observe a normal upstream close. This witness does not
verify general Survival play, equipment edits, durability, or pickup.

## One native Direct Survival stone break after an early abort

The separate exact local operator loads a prepared Survival lane with an
undamaged stone pickaxe selected on the server. One trusted early release
sends START, a swing, then ABORT. The independent pinned server's first
next-tick census verifies the target is still stone and the inventory is
unchanged. The next fresh hold waits for the matching START acknowledgment
before accruing its client-side 600 ms continuation. In packaged Chromium
the observed acknowledgment to FINISH took about 628 ms. The server was
not used to certify the timing rule.

The independent server ran the ordinary native break, with no fixture
block replacement or acknowledgment. Its next-tick census found only the
designated lower stone had become AIR and the complete inventory was
unchanged. The upper opening started as AIR and remained unchanged.
Chromium waited for both the final acknowledgment and exact AIR before
allowing fresh passage, observed 13,342 changed pixels at the original
camera, and crossed the gap in nine grounded movement updates on the
same socket. Synthetic browser tests exercise both ACK-first and
AIR-first delivery and verify that holding before START acknowledgment
does not count toward completion.

The native proxy close was not normal. This result covers exactly one
controlled Survival break. It does not verify durability, drops, loot,
general combat, player-authenticated servers, or a stable release.

## Native Direct entity lifecycle and scoped visual smoothing

In an independent read-only 26.2 lane, one native stationary pig was
tracked by the fixed observer and then removed. A second trial used native
relative position movement: the same pig traveled 1.375 blocks across
the view with no camera change. The private backend confirmed the same
tracked, moved, and removed entity ID and an unchanged world/player/
inventory baseline. No client gameplay packets or movement were sent.

The read-only browser display now blends eligible small relative entity
updates over 100 ms. The packaged real moving-pig trial captured six
drawn intermediate frames while the authoritative position was already
at the destination, checked three redundant stationary sync packets, and
saw the sprite move 111 pixels sideways. Removal restored the exact
initial image; terrain did not rebuild and a signed heartbeat still
round-tripped afterward. Corrective, large, or unqualified updates,
teleports, and fresh entity lifetimes do not blend. Targeting and
network authority continue to use the immediate server position.

Packaged synthetic Chromium separately verifies that a same-target sync
does not reset the blend and that a corrective sync, removal and reused
ID do not leave ghosts. The real socket still closed abnormally. This is
a position-only presentation improvement on the scoped read-only Direct
routes, not AI, animation, general server compatibility or a stable
release.

## Literal native server notices in Local Preview

The packaged read-only local preview reveals a small notices area when
stock system or action-bar text arrives from the authorized local server.
It does not enable player chat, commands, links, or external resources.
The list is bounded, plain text only, in flow below the game controls.
Empty action-bar text clears only the action bar. Leaving or a transport
failure hides and retires the session subtree.

On the independent owned EaglerXServer/Velocity → Minestom test,
the native server sent a stock system notice containing literal tag
characters, a separate native action-bar notice, and an explicit
action-bar clear. The browser displayed the tag characters unchanged,
kept the system notice after the clear, echoed a signed heartbeat after
the clear, and removed the notice DOM on trusted Leave. The server
confirmed the unchanged player, inventory, and world at its check
points. No client gameplay writes were observed. The local close
acknowledgment does not establish normal upstream close.

The portable Chrome fixture separately exercises typed native-shaped
components, an unsupported type that remains hidden, an untyped legacy
component after fresh Join, unchanged camera and focus, and no stale
history. Only a root literal or a bounded plain text compound is shown.
The exact native indication type=text is recognized once; other types,
styles, event properties and rich chat semantics stay unprojected.

## Read-only touch camera look

On the exact read-only Local Preview page, a trusted touch drag on the
active rendered canvas turns the local camera. Only one canvas contact
owns look at a time, separately from the D-pad. The input is bounded at
96 CSS pixels per axis per displayed frame. Other pointer types, scripts,
canceled contacts and a contact from an old viewport or world cannot
own look or replay a motion. Leave and corrections retire captured input.

In the packaged private EaglerX/Velocity test, Chromium emulated a
390-pixel mobile viewport. A native swipe changed yaw and pitch with
unchanged feet, no movement packets and a matching heartbeat, then a
fresh D-pad press moved along the new heading through the same socket.
There were no gameplay action writes. The portable Chromium test also
checks exact look diagnostics, script and mouse inactivity, blur
retirement, fresh rejoin with original view, and the scoped pad wire
movement. This is emulated touch, not physical Android or Chromebook
verification. The local Leave acknowledgment does not prove a normal
upstream close.

## Read-only authoritative inventory in Local Preview

The optional Inventory disclosure is collapsed on each Join. The panel
waits for a complete player-menu snapshot and an explicit selected
slot from the same session. It shows numeric hotbar, armor and offhand
counts plus a selected-slot marker. It does not make slots clickable,
accept inventory hotkeys, or expose item text, components, or tools
for editing. Closing the session removes the view.

On the independent pinned native server, the initial inventory was
empty; the server then seeded exactly one stone pickaxe and one wooden
pickaxe and published a stock complete menu. Chromium showed two slots
with one item each and the original server-selected slot. Attempting a
number key did not change the displayed selection, and a signed
heartbeat round-tripped after the snapshot. The server verified all
46 slots, the cursor, player, and terrain against its expected baseline
at disconnect. Trusted Leave retired the inventory panel. A local
close acknowledgment does not certify normal upstream close.

On this one optional display route, a foreign menu or a bounded inventory
receipt the client cannot interpret clears authority without interrupting
the rest of the session. The previous view does not become a fake empty
inventory. A fresh complete menu and selected slot are required before
display returns. Existing strict paths remain strict. Synthetic
browser tests confirm this reset and a waiting, collapsed fresh Join.
The preview is not a full inventory editor or an online release.

## Trusted sound control and a native pig cue

Local Preview sound starts off on every Join. The accessible sound
control accepts a trusted user activation for both Enable and Disable.
Only a live, rendered session can enable it. Toggling discards pending
cues; Disable and Leave stop active voices, release the context, and
do not replay cues on a later Enable. The control retires on Leave.

On the owned EaglerXServer/Velocity → Minestom stack, the server sent
three paced stock pig-ambient sound packets in an unchanged world.
The first and third were silent while disabled. Only the trusted
middle opt-in started Web Audio, producing an original nonzero 4,851-
sample mono cue at 22.05 kHz. A synthetic click could not change
consent; a trusted mute stopped the voice and closed its context.
The client echoed a signed heartbeat after the last muted cue and
sent no gameplay writes. The backend independently verified its
player, inventory and terrain baselines.

The packaged synthetic browser also verifies mute, Leave, and a fresh
Join without replay or audio asset requests. This demonstrates
browser playback of the original cue, not physical speaker output,
stock Minecraft audio coverage, or normal upstream close.

## Native resident and streamed chunk boundaries

The ordinary WebGL2 Local Preview crossed an adjacent chunk boundary
and returned on one trusted socket through the owned Direct
EaglerXServer/Velocity stack and native protocol-776 Minestom worlds.
On the first world, two independently streamed native columns
formed one continuous walkable surface. The player stopped at a
rendered second-column sandstone wall, then crossed back. Matching
signed keepalives bracketed the travel, and the server verified all
196,608 expected terrain cells and the unchanged player inventory.

A separate run started with three visible columns on the same path.
As ordinary grounded movement advanced the server's view center, the
stock server streamed a fourth, previously unseen column. Chromium
received native chunk coordinates and acknowledged a second batch.
It drew the new orange landmark, crossed into the column, stopped at
the wall, and returned across that seam. The world was preloaded on
the server, not generated on demand. The backend independently
checked all four columns (393,216 cells) and the unchanged inventory.
Both runs confirmed only browser-to-adapter voluntary close, not
normal upstream termination.

The packaged portable preview regression covers a later synthetic
column receipt, the two affected seam meshes, visible wall collision
and a grounded round trip without a write other than motion and
protocol acknowledgements. This is not proof of arbitrary worlds,
unloading behavior on an actual server, or stable multiplayer.

## Native desktop camera look

On the same owned Direct stack, a trusted primary mouse drag changed
yaw and pitch while the feet stayed fixed. Hover and scripted pointer
events did nothing. Looking alone sent no motion, rotation, or gameplay
packet. A later trusted W press sent grounded motion whose direction
matched the new yaw, not the join heading. Matched signed keepalives
were observed during and after the input, and the backend session
retired after normal browser-to-adapter Leave. The browser fixture also
checks loss of focus and reset on a fresh Join. No pointer lock or
upstream close guarantee is implied.

## WebGPU startup selection and WebGL2 fallback in Local Preview

An exact trusted Join may prepare WebGPU locally before it creates
a game socket. The renderer is prepared on a detached canvas, with
no new server choice. If preparation fails, the same Join opens one
socket using an untouched WebGL2 canvas. A conclusive failure is
remembered for later trusted joins on this page; a user cancellation
does not record a renderer failure. Canceling before preparation
settles does not open any socket. When a live WebGPU renderer fails,
the current session is retired; it is not marked as a normal Leave
and does not reconnect automatically. A fresh trusted Join after the
cooldown can use WebGL2.

The packaged mock test verifies Rust mesh replacement, draw updates,
authoritative read-only inventory, literal notices, startup cancel,
fallback, and a simulated device loss. The GL fallback renders real
pixels; the mock is not evidence that native WebGPU displays a frame.
The opt-in actual rejection case uses a real device request without
mocking the renderer, and expects GL only on a host whose WebGPU canvas
cannot submit. That platform behavior was observed independently with
a minimal Chromium pipeline containing no Radio code. Offscreen
software-GPU render and readback succeeded, but the attached canvas
lost its device on submission. Visible hardware WebGPU in normal play
and device performance still require verification.

The exact fallback package then joined the owned native Direct stack
on one socket after its actual WebGPU attempt. It rendered the fourth
native column with WebGL2, stopped at the far wall, crossed the seam
back, and matched signed native keepalives. The server's terrain and
inventory baselines stayed unchanged. Only normal browser-to-adapter
Leave was verified.

## One owned native crafting-table round trip

The fixed Local Craft page can earn one longer window only when its
original deadline finds live, nonempty terrain actually drawn for
the current movement epoch and scene. An unready connection still
times out at 15 seconds. An eligible session has at most 60 seconds
total from launch. Input and keepalives do not renew that cap, and
losing the world anchor invalidates the extension. Expiry is not
reported as successful completion. This does not alter other pages'
deadlines or the required clean close for a complete Craft session.

In the owned, no-egress Direct proxy and protocol-776 Minestom
fixture, Chromium drew the crafting table and opened it only on a
trusted right-click. It sent one fill and one output pickup.
The server used its native block acknowledgement and inventory
click, with a fixture-owned rule for one oak log into four planks.
Full authoritative menu revisions 1, 2, and 3 confirmed the result.
Chromium displayed four oak planks on the cursor; the server
independently checked its real cursor, all menu and player slots,
and every cell of the unchanged terrain on the next tick. The
browser matched signed keepalives before and after pickup, and sent
no other gameplay writes.

The operator then disposed of the browser; independent logs showed
session retirement, not a normal upstream close. This proves the
single fixture-owned recipe across the native path, not stock
vanilla recipe discovery, general inventory actions, or stable play.

A separate packaged Chromium test injects a synchronous failure in
the selected renderer's initial mesh upload or draw. It observes
one owned socket retire in each case, no automatic retry, and a
new WebGL2 session only after another trusted Join. A late callback
from the retired renderer cannot affect that session. These are
injected failures, not measurements of a physical GPU.

## One trusted desktop jump in ordinary Local Preview

On the exact Local Preview page, focused desktop keyboard input can
request a single jump only when the canvas has a current render,
valid ground support, and a fine hover pointer without touch or a
coarse pointer. Untrusted, modified, repeat-only, and off-canvas
Space do not request a jump. Midair requests cannot queue the next
jump. Focus or authority loss and Leave discard old input. Visible
physics outside the focused session is not proof of a transmitted
landing. Other observer pages and touch input are unchanged.

The owned native Direct-to-protocol-776 server saw one stationary
jump from a grounded baseline. Rust and Chromium rendered it; the
server saw six rising and five descending samples, a feet height
near 2.252 blocks at the peak, and a return to a grounded y≈1.
Holding Space and sending a genuine browser repeat did not launch
a second jump. A fresh W press then moved on the ground. Signed
heartbeats matched before and after, and the backend independently
verified player inventory, cursor, and all 98,304 expected terrain
cells. No gameplay writes other than motion were sent.

The normal trusted Leave closed only the browser-to-adapter leg
cleanly. That is not an upstream clean-close guarantee. Portable
Chromium also tests quick taps, repeat rejection, off-canvas input,
touch emulation, and contradictory pointer capabilities; none of
those tests establishes broad server or device compatibility.

## One coarse-touch jump in Android-emulated Local Preview

The exact touch preview keeps four directions and adds a separate
Jump button. The game needs a current focused render and valid
ground support. A trusted primary finger has to complete a tap on
that button. Holding it cannot repeat or trigger before release.
Dragging out, cancellation, a second finger, focus or authority loss,
and Leave discard a pending tap. Desktop Space and other preview
routes keep their existing behavior.

Against the owned Direct-to-protocol-776 test server, Android-emulated
Chromium received a real touch down, held it without jumping, and
launched one rendered jump when that same finger released. Scripted
events, canceled touch, and a second finger did not move it. The
native server saw one fixed-lane ascent to feet y≈2.252, descent,
grounded landing, then fresh D-pad movement. Signed keepalives
matched before and after. The server independently verified terrain
and inventory, and the client sent no other gameplay writes.

These were trusted Chromium input events in an Android-like viewport,
not a physical phone or tablet test. The browser-to-adapter Leave
closed normally; upstream normal termination was not asserted.

## One same-socket Creative break and replacement

The separate Creative Round Trip page is a disposable loopback
operator. It accepts no target address or profile from the page.
Ordinary Local Preview and Local Play remain read-only. The operator
permits one trusted break and one trusted replacement at the same
fixture coordinate, only after the required movement and rendered
world states. The exact acknowledgement and a newer matching block
update are both required for each edit. A current draw is required
before moving to the next phase. Missing, out-of-phase, or stale
proof cannot report successful gameplay.

On one owned Eaglercraft Direct session through the pinned private
proxy to the independent native server, Chromium first collided with
the closed wall. A trusted click broke the exact stone. The browser
saw acknowledgement 1 and rendered the server's AIR update. A fresh
walk crossed the opening and returned. A trusted right-click on the
exact floor support placed the stone. Acknowledgement 2 and the
server's STONE update restored the rendered wall, and another
fresh walk stopped at it. Same-camera screenshot pairs changed at
both edits. Scripted and out-of-phase clicks sent no actions. The
only optional action packets were dig, swing, place, and swing.

The native server independently verified only that cell changed
after the break and that every expected terrain cell was restored
after replacement. The selected stack, inventory and cursor were
unchanged. Signed keepalives matched before and after. The gameplay
proof was collected before deliberately disposing the operator.
This was not a normal upstream-close proof, nor general Creative
editing, Survival, or broad server compatibility.

## Two separately connected native players and visible identity

The ordinary fixed Local Preview can show a nearby name only when
the validated stock profile UUID matches a current remote player
actor and the owned renderer's current draw sees that actor through
loaded, unobstructed terrain. Missing, hidden, local, ambiguous or
retired records are not displayed. The list uses plain text and
never grants a write, talks to another service, or persists names.
It is not a server-wide roster, a skin match, or account verification.

In the owned no-egress Direct fixture, one Chromium viewer connected
through the fixed Eaglercraft route. A separate fixed offline Java
TCP client connected to the same independent native world. Both
were real accepted sessions, not scripted entity spawns. The viewer
received the peer's matching stock PlayerInfo and player-type 156
spawn. The bounded list displayed exactly the corresponding name.
The second client made one grounded move. Native terrain and
inventory stayed unchanged, and the browser observed the same
actor move about 134 pixels with its own camera fixed. Native
player-info and actor removal cleared the displayed name and
restored the exact baseline pixels after the peer disconnected.
A fresh trusted W then moved the viewer on its continuing session.

The viewer matched signed keepalives and sent no gameplay writes
apart from motion. The second client voluntarily ended its local
TCP stream. Browser Leave closed normally only against the adapter;
normal upstream termination was not asserted. This is one-way native
movement during overlap, not public authentication, real chat,
simultaneous bidirectional play, or physical device validation.

## Native Direct world transfers and the ready-world label

The ordinary fixed Local Preview shows a local label only for known
Overworld, Nether and The End keys, after the accepted current world
has sent its readiness packet and drawn current terrain. It clears
the label immediately on a scene reset, even a same-world respawn,
and on Leave. It doesn't show unfamiliar server keys or infer the
world from the color of the floor.

On one owned Eaglercraft Direct session, native server instance
changes moved the browser from Overworld to Nether and back.
Each visit supplied two verified absolute corrections and one stock
feet column; the native server received exact confirmations and one
Player Loaded per visit. The browser rendered both different rock
and Nether terrain and showed the expected current labels. Held W
and actual repeat events did not carry into either new epoch; a
fresh trusted press moved the player on the ground each time.
Signed keepalives matched before and after. Both worlds and
inventory stayed unchanged except for the player's legitimate travel.

The native transfer uses stock server instance changes in a test
world, not vanilla portals or terrain generation. The End label
was tested in portable Chromium only. Browser Leave was clean to
the adapter; normal upstream closure and physical devices were
not asserted.

## Native Health, Food and Experience in Local Preview

The ordinary fixed preview shows fresh validated server vitals after
the current world's readiness and render. Health and food appear
together from one complete native health receipt. Experience is
independent and stays hidden until its own receipt. Old world values
never survive a respawn, even into the same world. Leave, renderer
failure, or invalid packets retire the panel. The display does not
infer maximum health or render server-provided labels.

On the owned Direct fixture, the browser rendered health 20 and
food 20/20. The native server then sent controlled health 13.5 and
food 15/20, plus level 4 at 37.5% progress; the HUD displayed whole
percent progress. Native recovery returned health and food to 20
and 20/20 without resetting XP. Stock saturation was validated on
the wire, not shown as a guessed UI value. Fresh trusted grounded
movement still worked. Signed keepalives matched, and the server
independently checked unchanged terrain and inventory. There were
no optional gameplay writes.

The server used controlled native setters on a disposable player,
not combat, death, hunger simulation or a physical device result.
Browser Leave closed normally only to the local adapter.

### Bare-hand Survival on the owned Direct operator

In the fixed, offline 26.2 room, an independent native server and browser
observer verified one bare-hand Dirt removal on the same official-proxy Direct
connection. The fresh Survival menu had 46 empty slots and an empty cursor;
only the selected slot zero, exact grounded starting pose, and the current
rendered Dirt target admitted the trial. A trusted hold sent START sequence 1
and a single main-hand swing. The native server acknowledged START and kept the
target intact. The browser waited about 762 ms after receiving ACK1 before
FINISH sequence 2 (the independent server witness measured 770 ms from its
ACK write to FINISH reception). Exact native ACK2 and target AIR preceded the
accepted opening draw, with 21,670 pixels different at the same camera.
A fresh W crossed the opening, with a grounded position near z=7.55 accepted
by the server. The next-tick and disconnect checks found no non-target terrain
change, spawned drop, or inventory/cursor mutation.

The unchanged browser deadline is 15 seconds. At the default native keepalive
cadence the gameplay evidence passed before timeout, but the second requested
heartbeat did not fit. A repeat with the stock native timer configured for this
owned test at 2.5 seconds proved matching signed keepalives before and after
gameplay. The operator was then disposed of intentionally: this is not evidence
of a normal upstream close. Portable Chromium separately checks both ACK/AIR
orders, early-release retirement, no additional dig, and normal/abnormal
synthetic close paths. This exact numeric-loopback operator leaves ordinary
Local Preview read-only. It does not verify drops, tool wear, server-imposed
vanilla mining timing, ordinary Survival, public authentication, or physical
devices.

A repeatability pass on the same running native server used three independent
Chromium sessions. The first two each removed Dirt and crossed a separate
freshly initialized room. The third used ordinary read-only Local Preview to
rejoin the first, still-running edited room after the prior player was
removed. Its initial authoritative column already contained AIR at the
target, and a fresh grounded W crossed without any block update or optional
write. Each session exchanged matching signed keepalives before and after
gameplay and the server independently confirmed clean player retirement and
unchanged non-target state. This proves continuity in the running server, not
save/restart persistence. The adapters observed browser-leg 1001 for the
operator disposals and 1000 for trusted read-only Leave; they observed
upstream abnormal 1006 without a forced grace timeout in all three. This
does not establish upstream normal closure or sustained interactive play.

### Five-minute post-action observation and same live room rejoin

The same owned native Direct run admitted the exact scoped bare-hand break
and grounded passage, then left the observer connected and looking at the
opening without additional movement or action writes. The browser observed
301.308 seconds after the gameplay proof. The independent native server
verified 300.998 seconds from its accepted grounded passage, with 120 matching
signed stock keepalives and at most 2.550 seconds between accepted replies
using the 2.5-second lab cadence. The browser independently matched 119 and
kept the WebGL2 frame visible through eleven screenshot checks. One native
lighting receipt changed only the renderer’s revision/build counters; the
camera, mesh vertex count and visible terrain remained consistent. The native
world, inventory and player position passed their independent census.

The operator then used trusted Leave. The local browser connection closed
with code 1000, the old native player retired, and a new read-only browser
connection to the same live room received AIR at the target in its initial
column and crossed the opening without an optional write. A fresh signed
heartbeat was witnessed on either side of that passage. The upstream adapter
observed 1006 on both attempts without forcing its grace timer. No valid
upstream close frame was established. This tests a five-minute observation
after one verified action, not five minutes of active gameplay, arbitrary
server play, world saves or restarts, or a stable release.

### Reusable Creative actions in the owned Direct sandbox

The dedicated numeric-loopback sandbox admitted two distinct trusted mouse
actions in one normal Creative movement session. Before either action,
stock 26.2 confirmed the complete one-stone inventory, the current grounded
pose, a rendered native column and signed liveness. The first action
left-clicked one aimed Stone block to break it; after fresh sideways motion
and a new trusted aim, the second action right-clicked the top of a separate
Stone support to place. The target cells were selected by the actual drawn
camera, not fixed action coordinates in the client.

The independent server confirmed both native requests, authoritative AIR
and STONE, ACK sequences 1 and 2, movement before, between and after the
edits, and an unchanged non-target ground and inventory census. Chromium
observed 14,825 and 15,123 changed pixels from respective fixed camera
comparisons. The only optional writes were break, swing, place, swing.
Both endpoints observed matching signed liveness around gameplay. Trusted
Leave confirmed local code 1000, and the native room retired. This does
not demonstrate a normal upstream close.

This deliberately disposable Creative sandbox has a bounded fixed plot,
admitted block states, one in-flight action, eight total attempts, and a
two-minute session in the initial batch. It does not expose mutations in
ordinary Local Preview.
It does not establish representative Creative/Survival gameplay, public
server authentication, physical devices, or stable release parity.

### Active Creative endurance and same-room read-only return

A rendered current ground pose, the canonical resident plot and the complete
plain-Stone hand must now qualify within 15 seconds. Success permits normal
scope-limited gameplay up to the original 340-second cap; it does not start
another clock. The adapter's absolute 350-second ceiling is independent.
An unsupported or missing plot cannot authorize optional gameplay sends.
The eight-attempt and per-action limits still apply.

The exact packaged browser actively played on one owned native Direct 26.2
connection. The independent server recorded 305.979 seconds after readiness,
grounded movement in all six 50-second intervals plus fresh movement at
305.781 seconds, and 121 matched signed stock heartbeats (maximum gap
2.564 seconds at the 2.5-second lab cadence). Chromium drew eleven
independent trusted movement samples with no added optional packet types.
It broke A and placed B under fresh look and motion, with matching native ACKs
and 143.841 seconds between the independently confirmed edits. The two
fixed-camera images changed by 15,596 and 15,120 pixels respectively.
The native census found no other changes to the disposable room or inventory.

After trusted local code-1000 Leave and native eviction, a fresh read-only
browser connection loaded the same living room under a different native
player ID. Its first column already held A as AIR and B as STONE. A fresh
grounded W crossed the retained opening, with signed heartbeat matches
before and after and no new optional gameplay writes. The upstream close
handshake, disk/save persistence, public account compatibility, broader
world/gameplay coverage and physical devices are not verified by this trial.

### Manual writable reconnect on the same browser page

The exact numeric-loopback Sandbox now permits one second trusted Join in
the same document. It requires the first requested browser-local Leave
and actual old socket retirement, then an independent one-second cooldown.
The same-origin readiness request cannot open a socket. An abnormal,
unsolicited, errored or forced ending cannot grant another join, and the
third attempt stays disabled. Server gameplay authority is still required.

On the owned stock 26.2 native server and exact Chromium package, the first
session broke A and placed B with ACKs 1 and 2. After trusted local 1000
and native eviction, the same document opened its second socket after
1.3365 seconds. The same still-running room's initial column already held
A AIR and B STONE. A fresh native Creative actor and trusted new aim placed
Stone at A with a new sequence 1; the server confirmed it and 15,777
pixels changed at the same camera. Independent native checks confirmed
grounded travel and signed liveness on both sockets, the intended edit
census, and no non-target terrain or inventory changes. The second trusted
local Leave retired it too; there was no automatic or third dial.

This is a writable reconnect on one owned Plot, not disk persistence,
upstream close-handshake proof, arbitrary Creative or Survival, physical
device support, or release readiness.

### Independently aimed repeat Survival holds

The exact separate owned Survival Sandbox admitted two distinct bare-hand
Dirt breaks with normal grounded W/D travel and separate trusted middle
mouse aiming before and between the held left presses. The client refused
mining before current native readiness and an empty canonical hand. Boot
may deliver more than one validated position correction; no player edit
is admitted before PlayerLoaded, and a later correction retires edits.

On the genuine 26.2 Direct socket, Chromium measured 759.849 ms and
778.505 ms from the respective START ACK receipts to sending FINISH.
The native witness independently measured 788 and 807 ms from its outgoing
START ACK to FINISH reception. Native sequence ACKs 1–4, matching raw AIR,
and real WebGL2 draws confirmed both coordinates without prediction.
The fixed-camera images differed by 25,756 and 25,762 pixels. The only
optional writes were START, swing and FINISH for each independently
aimed target. Native grounded travel resumed afterward, signed stock
keepalives matched before and after, the remaining terrain and empty
inventory passed their independent census, and trusted Leave confirmed
a local clean close and old native player retirement.

The portable Chromium case checked both pairings of authoritative receipt
order, no credit before START ACK, no replay from a spent press, and
retirement of optional writes on early release without sending ABORT
or FINISH. Native early-release recovery, drops, broader Survival, disk
persistence, public authentication and the upstream close handshake
are not established by this exact local fixture.

### Owned read-only HTTPS/WSS profile

The standalone Rust package includes an exact numeric-loopback HTTPS
profile with no editable address, username, public login, or insecure
fallback. It requires an enabled trusted Join in that document. Only a
live rendered WebGL2 world, current PlayerLoaded epoch and a successfully
sent Play heartbeat reply authorize its read-only presentation and trusted
movement. Leave requires its own trusted control and a clean Close event
from that browser socket.

In a separate no-egress Chromium run, the exact package used a disposable
short-lived IP-SAN certificate pinned to that browser process, never a
blanket certificate-error override. The browser verified HTTPS TLS 1.3 and
one same-origin WSS upgrade to the owned gateway. WebGL2 drew terrain
(426,232 pixels differed from the sampled background threshold), and a
trusted grounded W approach hit a solid wall with 14 displacement reports.
The native 26.2 witness independently confirmed the matching collision
report and accepted position, two matching signed stock keepalive replies
around the traversal, zero optional gameplay writes, and unchanged terrain
and all 46 inventory slots plus cursor. A trusted Leave produced a clean
browser-local 1000; the native witness separately confirmed eviction.

TLS terminated at the local gateway; its upstream stock EaglerX/Velocity
hop used numeric loopback WS. This does not verify upstream normal closure,
public trust or authentication, arbitrary server selection, devices,
production hosting, or release readiness. Chromium also checks that the
packaged page and its raw Wasm binding cannot open an HTTP loopback socket,
even though Chromium treats that origin as potentially trustworthy.

### Grounded secure traversal across two native columns

A second owned HTTPS/WSS run loaded two adjacent, independently decoded
stock-height columns in one native 26.2 session. The first floor was Stone
(raw state 1); the second was Red Sandstone (raw state 13247) with a wall.
Both were resident before movement. The browser's renderer and chunk
label followed trusted grounded W to the second region and fresh S back
to the first, showing `0,0 → 0,1 → 0,0`. The near-screen WebGL2 crop
showed Stone, then Red Sandstone, then Stone coming back into view.

The native witness independently accepted the forward crossing, solid
wall collision, and return. Three signed replies were seen in the
browser, with stock handler readback matched before and after the
traversal. The witness checked all 196,608 cells and all 46 slots plus
cursor; no optional gameplay writes occurred. Stock forget notifications
outside the two resident columns did not evict either. Trusted browser
Leave confirmed local 1000, and the native witness verified actor eviction.

This test proves movement between existing resident columns, not lazy
initial streaming, arbitrary world sizes, general player interactions,
public TLS trust or normal upstream close.

### Native column arrives only after movement

The same exact secure browser runtime next began with three Stone columns.
On this finite owned stock server, a real grounded W crossed the first
view-center boundary. Only then did the fourth stock column arrive on the
same WSS socket. Its decoded full-height packet had a distinct Red
Sandstone floor and wall. The native view-center receipt and send were
independently tied to the accepted grounded position. The renderer
rebuilt the affected terrain, and a fresh W moved into the newly received
column and hit the wall. Fresh S returned to the prior Stone column.
The fixed lower image crop independently showed Stone, Red Sandstone,
and Stone again. The browser sent no optional gameplay commands.

Five signed Play replies were seen on the browser socket, with exact
matching stock native receipts on either side of the traversal. The native
witness checked all 393,216 cells and the unchanged 46 slots plus cursor.
An optional stock forget of the old initial column occurred while crossing
forward. No old-column resend occurred in this run. Trusted Leave gave
a clean browser-local 1000; the native actor was separately evicted.

This proves a genuinely deferred native view subscription under these
constraints. It does not establish server-side generation, public login,
general playability, a hardware WebGPU path, or normal upstream closure.

A follow-up exact package repeated the deferred-column round trip using
trusted ArrowUp and ArrowDown instead of W and S. A scripted ArrowUp
left the camera stationary and did not send displacement. Real arrows
crossed into the late fourth native column, hit the wall and returned
to the preceding Stone; native authority and real WebGL2 pixels agreed.
On the secure profile, both sets of movement keys require focus on the
current game canvas. Other fixture bindings stayed unchanged.

### Secure touch movement in Android-emulated Chromium

At 390×760 with actual Chromium touch/coarse input emulation, the owned
secure profile showed exactly four computed 44px-or-larger directions.
There was no Jump or gameplay action control. A Chromium-dispatched
trusted touch drag changed the rendered camera, then a reverse drag
restored it. Neither drag moved the player or sent a movement packet.
Scripted inputs were inert, and genuine cancellation or canvas focus
loss released the held contact without rearming it.

Fresh trusted D-pad holds then crossed the stock view center, caused
the fourth native column to arrive on the same WSS connection, hit its
Red Sandstone wall and returned to the preceding Stone column. Browser
pixels independently changed from Stone to Red Sandstone and back.
The exact native witness verified grounded crossing, paired signed
heartbeats around the traversal, unchanged terrain and inventory, zero
optional writes and actor eviction after browser-local clean Leave.
No physical Android or Chromebook device or upstream normal close was
verified by this run.

### Explicit selection of one owned local profile

A separate opt-in HTTPS picker starts with no selection. The sole test
row is the owned no-auth 26.2 profile. Its browser binder receives only
the original trusted Join event, validates the actual selection on that
document, and derives the existing same-origin WSS route with the fixed
test identity. No addresses, account credentials, settings writes, or
automatic retry are accepted. The original secure fixture and the
offline static page remain separate.

Chromium verified that a scripted selection and an untrusted Join did
not dial, then selected the owned row with a trusted keyboard action
and separately joined. The browser opened exactly one pinned local
TLS/WSS socket; the native 26.2 witness confirmed the same fixed test
identity, two terrain columns, grounded movement into the second
column, wall contact and return, and exact signed liveness. Real WebGL2
pixels changed with the terrain. Optional gameplay writes remained zero.
A trusted Leave closed the browser socket and the native actor was
independently evicted. This is not arbitrary-server selection, account
authentication, physical-device testing, or normal upstream closure.

### TLS-only writable Survival experiment

The separate opt-in `local-secure-survival.html` page reuses the confined
Survival sandbox controls. The Rust binder admits only the exact numeric
loopback HTTPS page and derives the matching WSS path. It requires the
original trusted Join and retains the existing trusted Leave, bounded
session, empty-hand and two-disposable-target limits. Neither the read-only
secure route, the picker, nor the offline artifact can enter this scope.

The packaged browser suite exercises real Chromium through local TLS 1.3
with a stock-format synthetic peer, including completed hold and early
release. A separate no-egress native interoperability run used the pinned
EaglerX/Velocity/Minestom 26.2 fixture. On a single local WSS session,
trusted input moved and aimed between two bare-hand Dirt breaks. Native
START/FINISH receipts preceded authoritative block changes; real rendered
pixels changed independently. The server checked the world census and
matched signed liveness before and after the actions. Trusted browser
Leave closed the browser socket with code 1000; native actor retirement
was proved separately. This does not establish an upstream normal close,
account authentication, reconnecting via this TLS sandbox, physical-device
support, general writable gameplay or production readiness.

### Writable retained-room rejoin over local TLS

The separate `local-secure-sandbox.html` serves the same owned Creative
Plot controls over numeric loopback HTTPS. The first trusted Join can open
only its fixed same-origin WSS route. A second trusted Join requires a
clean requested browser Leave, full adapter retirement and the existing
monotonic one-second cooldown. There is no automatic second socket. The
readiness route is same-origin and cannot dial; a third Join stays disabled.
Peer-first, unsolicited and abnormal closes do not grant another socket.

On the pinned 26.2 stock proxy/native fixture, the first trusted browser
session broke A and placed B. After browser-local code 1000 and independent
native eviction, the same Chromium document started its second WSS session
about 1.34 seconds later. A fresh native actor saw the retained first edits
in its initial column, and successfully placed Stone at A with a new stock
sequence 1. Native signed heartbeats, matching receipts, real WebGL2 pixel
changes and the final edit/retirement census passed. The browser made exactly
two serial TLS 1.3 connections with the one disposable loopback adapter.
The Rust-only static package does not include this fixture. This is not
production deployment, general server compatibility, disk persistence, an
upstream normal-close assertion, or a physical-device test.

### Coarse-pointer movement and look in secure Creative

Only the sealed secure Creative page can add four movement buttons when
the browser reports both touch contacts and a coarse pointer. The buttons
become usable only on a visible, focused, grounded current frame. A
trusted cancellation, release, focus loss or retired session clears the
held contact. Keyboard movement still works without either capability.
The separate visual drag changes only the rendered heading. A drag itself
does not send aim, position, edge-jump, inventory or edit commands.
Touch editing remains unavailable.

The exact package used real trusted touchscreen events in Android-emulated
Chromium while joined through the owned native EaglerX/Velocity/Minestom
26.2 route. It verified grounded touch movement in both writable TLS
lifetimes, no writes during touch input, real rotated pixels and return
to the prior view with no wire movement during the drag. Ordinary
desktop controls separately performed the scoped edits before and after
the same-page rejoin. The server verified both actors' retirement and
the retained edit census. Synthetic Chromium also verified cancellation,
release, focus loss and one-sided device detection. This is emulation,
not physical-device support or public multiplayer readiness.
