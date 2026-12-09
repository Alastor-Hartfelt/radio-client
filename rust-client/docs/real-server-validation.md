# Controlled Radio 26.2 validation

Normal CI tests use independently authored peers bound to 127.0.0.1. They do not establish compatibility with an actual Minecraft world, the original Eagler client, or an Internet server.

## Choose a test route

- **Java via Wisp v1:** an owner-authorized staging server pinned to Minecraft Java 26.2 (protocol 776), or a disposable local Mojang 26.2 instance whose operator has already reviewed and accepted the license. See [26.2 release and official server download](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-2) and the [Minecraft EULA](https://www.minecraft.net/en-us/eula). For a local test, use Java 25, bind the server and Wisp relay to loopback only, and scope the relay to that exact server port. Do not expose an offline-mode server or turn Wisp into an arbitrary network proxy. Do not enable online mode merely for this first anonymous functional test.
- **Direct EaglerX:** separately validate against a permitted 26.2 EaglerX staging endpoint. First capture the original Radio client's negotiation in an isolated loopback-only browser environment. This route is not interchangeable with a Java TCP stream. Do not send Java stream frames or accept server terms on the user's behalf.

If the only available backend is Serverplex, identify and get authorization for a dedicated staging endpoint first. A 1.21.11 backend is not itself a 26.2 validation. Do not modify a production world, connector, Radio branch, or Vercel alias for testing.

## Separate transport smoke from playability

Start with a configuration or first-column smoke test through the selected transport. A successful configuration proves only that the offline login and configuration exchange completed. The first-column probe closes once it can render one recognized world column; moving afterward is local and does not prove the server accepted movement. The current interactive fixture also has a short safety timeout, so it cannot stand in for the five-minute acceptance test below.

A pass through Wisp does not verify Direct EaglerX. Keep the two results separate and record the first unsupported packet or block state by numeric ID if a check stops. Never relax the normal protocol checks just to make a smoke result pass. A placeholder-render test, if explicitly requested, is separate from block-for-block accuracy.

## Evidence to collect

Record the exact Rust commit, test account type (never credentials), transport and verified protocol number. Use a disposable world. Restrict logs to packet type, size, and actionable errors, not chat, cookies or credentials.

1. Join from Chromium over the intended route. Confirm configuration completion, server-confirmed spawn, visible browser pixels from chunks and discovery of new terrain as the player moves.
2. Move into a known wall and around it. Prove the server saw movement and that client and server positions agree. Break/place a permitted block in the disposable world and verify server acknowledgement, resulting geometry, collision, and a second observer or reconnect.
3. Keep the connection open for at least five minutes with actual gameplay and keepalives; verify no repeated stalls, unbounded cache growth or silent packet loss. Disconnect, join again, and confirm the edited world and fresh session state.
4. Report desktop Chromium, Chromebook and Android browser results separately. Do not infer touch controls, WebGPU, or hardware performance from one desktop test.

The first stable playable alert requires steps 1–3 passing without blocking failures. It does not imply shipping the full rewrite or authorization to deploy.
