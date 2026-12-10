const join = document.getElementById("local-join");
const status = document.getElementById("local-session-status");
const renderer = document.getElementById("status");
const canvas = document.getElementById("game");
const store = document.getElementById("local-store");
const close = document.getElementById("local-close-crafting");
const storageStatus = document.getElementById("local-store-status");

function exactPage(href) {
  const match = /^https:\/\/127\.0\.0\.1:([1-9]\d{0,4})\/local-secure-craft-(?:storage|recipes)\.html$/.exec(href);
  const port = Number(match?.[1]);
  return match !== null && port <= 65535 && port !== 443 && globalThis.isSecureContext === true;
}

function show(state, message) {
  status.dataset.state = state;
  status.textContent = message;
}

if (!exactPage(location.href)) {
  show("blocked", "Open the secure numeric loopback page provided by the Radio test harness.");
} else {
  let binding, used = false, owner, stored = false, closing = false;
  const updateStorage = () => {
    const stage=storageStatus.dataset.nativeState;
    const labels={
      waiting:"Waiting for an authoritative pickup.",
      ready:"Four planks are confirmed on the cursor. The owned empty slot is ready.",
      pending:"Storage requested. Waiting for the server.",
      confirmed:"The server confirmed four planks in inventory and an empty cursor.",
      closing:"Close requested. Waiting for the server.",
      closed:"The server closed the crafting menu. Focus the world to move again.",
      unavailable:"The storage request is unavailable or no longer owned.",
    };
    store.disabled = !owner || stored || stage !== "ready" || !exactPage(location.href);
    storageStatus.textContent = labels[stage] ?? labels.waiting;
    close.disabled = !owner || closing || stage !== "confirmed" ||
        storageStatus.dataset.nativeClose !== "ready" || !exactPage(location.href);
    const craftPanel = document.getElementById("fixture-craft");
    if (craftPanel && (stored || stage === "pending" || stage === "confirmed")) craftPanel.hidden = true;
  };
  const storageObserver=new MutationObserver(updateStorage);
  storageObserver.observe(storageStatus,{attributes:true,attributeFilter:["data-native-state","data-native-close"]});
  store.addEventListener("click", event=>{
    if (!event.isTrusted || !owner || store.disabled || stored || !exactPage(location.href)) return;
    if (owner.store(event) === true) {
      stored = true;
      store.disabled = true;
      updateStorage();
      storageStatus.textContent = "Storage requested. Waiting for the server.";
    }
  });
  close.addEventListener("click",event=>{
    if (!event.isTrusted || !owner || close.disabled || closing || !exactPage(location.href)) return;
    if (owner.closeMenu(event) === true) {
      closing = true;
      close.disabled = true;
      storageStatus.textContent = "Close requested. Waiting for the server.";
    }
  });
  join.addEventListener("click", async event => {
    if (!event.isTrusted || used || join.disabled || !binding || !exactPage(location.href)) return;
    used = true;
    show("connecting", "Joining the owned crafting world.");
    const inspect = () => {
      if (status.dataset.state !== "connecting" || renderer.dataset.state !== "ready" ||
          renderer.dataset.renderer !== "webgl2" || canvas.dataset.fixtureRenderActive !== "true" ||
          !(Number(canvas.dataset.vertices) > 0)) return;
      show("active", "Local world rendered. Aim at the table and right-click.");
      if (document.activeElement === join || document.activeElement === document.body) {
        canvas.focus({preventScroll:true});
      }
    };
    const observer = new MutationObserver(inspect);
    observer.observe(renderer, {attributes:true,attributeFilter:["data-state","data-renderer"]});
    observer.observe(canvas, {attributes:true,attributeFilter:["data-fixture-render-active","data-vertices"]});
    try {
      // The Rust gate receives the actual enabled Join event before any await.
      const session = binding(event);
      join.disabled = true;
      if (typeof session?.done?.then !== "function" || typeof session?.store !== "function" || typeof session?.closeMenu !== "function") {
        throw new Error("The crafting storage owner did not attach.");
      }
      owner = session;
      updateStorage();
      inspect();
      await session.done;
      show("closed", "The local crafting session ended. Reopen the test page to try again.");
    } catch {
      show("error", "The local crafting session ended. No successful recipe is assumed.");
    } finally {
      join.disabled = true;
      observer.disconnect();
      owner = undefined;
      storageObserver.disconnect();
      updateStorage();
    }
  });
  async function prepare() {
    try {
      const wasm = await import("./pkg/radio_rust_web.js");
      await wasm.default();
      if (!exactPage(location.href) || typeof wasm.probe_eagler_local_secure_craft_storage !== "function") {
        throw new Error("Secure craft controls unavailable.");
      }
      binding = wasm.probe_eagler_local_secure_craft_storage;
      show("idle", "Ready to join the owned crafting world.");
      join.disabled = false;
    } catch {
      show("error", "The secure crafting controls could not start.");
    }
  }
  void prepare();
}
