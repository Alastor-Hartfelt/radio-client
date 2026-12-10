# Legacy video settings, offline Rust preview

The preview reads typed `scale`, `hidpi`, `dynamic`, and `targetFps` from Radio's existing
`rise.config` record. The source choices are in [Radio Video Settings](https://github.com/Alastor-Hartfelt/radio-client/blob/6db624363f11ea7dcbdeae77cedb5d516255798b/src/rise.js#L861-L866):
100%, 85%, 75%, 60%, and 50%, with a separate HiDPI toggle. Unavailable
or incorrectly typed settings use the Rust preview's defaults (100%
and HiDPI allowed). Dynamic Resolution stays off unless explicitly enabled. Unsupported fields are neither interpreted nor erased.

The CSS game area stays at its layout size. Rust changes only the backing
buffer using current device pixel ratio, capped to 2x, then fits both buffer
limits (2048 x 1536) with one shared factor. This reduces pixel work without
altering movement, networking, render distance, or game layout. It does not enable the original Chromebook automatic preset or prove a measured physical-device FPS improvement.

The optional Video Settings dialog drafts these controls. Trusted Apply
changes the current standalone page. Cancel and Escape leave the active
settings alone. It never writes `rise.config` and resets to the imported
preferences when the page is reloaded.

An opt-in Rust controller compares terrain draws during actual foreground
camera movement to the selected 20–120 FPS target. It takes two slow
one-second windows to lower one step and four windows with headroom to
raise one step. It never exceeds the chosen manual scale or falls below
50%. Idle, lost focus, hidden tabs and stalled clocks discard timing
evidence instead of driving the resolution lower. It measures requested
terrain draw submissions, not hardware GPU time or monitor refresh.

A separate Chromium run paced delivery of real animation callbacks to
reproduce slow foreground movement without forging timestamps or draw
work. The opted-in buffer stepped down while retaining the same CSS size
and visible terrain. An idle or incorrectly typed opt-in stayed fixed.

Actual headless Chromium WebGL2 resized the live drawing buffer and rendered
terrain at both sizes without a socket. The host's software WebGPU canvas
lost its device during a submitted frame on the baseline and on a minimal
independent canvas. Auto mode selected a fresh WebGL2 canvas successfully.
This does not certify hardware WebGPU; a physical device witness remains
necessary.

The exact package kept the separate stock 26.2 TLS Survival path working:
two native break acknowledgements were followed by authoritative updates,
fresh WebGL2 terrain pixels and grounded movement. Signed liveness and
independent actor retirement passed. The offline Video Settings controls
did not change the multiplayer scope.
