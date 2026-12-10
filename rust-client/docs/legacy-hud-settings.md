# First narrow Radio HUD compatibility slice

The standalone Rust preview's FPS display uses the original Radio settings
contract: the Boolean `fps` in `rise.mods` defaults to enabled. The
`fpsCorner` values are `left` and `right`. Left is the default, and
missing or numeric profile versions below 3 resolve to left without
rewriting the old profile. This is distinct from the original engine's
FPS/TPS performance option.

Radio's own [original defaults and migration](https://github.com/Alastor-Hartfelt/radio-client/blob/6db624363f11ea7dcbdeae77cedb5d516255798b/src/rise.js#L59-L71)
and [HUD option entry](https://github.com/Alastor-Hartfelt/radio-client/blob/6db624363f11ea7dcbdeae77cedb5d516255798b/src/rise.js#L887-L895)
are the reference. The new adapter reads only these typed fields and the
version; invalid fields receive safe defaults. It performs no settings
writes, schema upgrade, or unknown-key cleanup. It does not move older
settings between browser origins.

The display samples successful nonempty terrain draw submissions from
Rust and ignores idle scheduler ticks. It does not claim to count
physical display refreshes or GPU completions. The browser regression
used separate synthetic records in Chromium, verified no write
to the named settings record, and checked idle and active
WebGL2 counts. This is one compatibility slice, not the complete Mod Menu,
HUD, original keybinds, or production client.

## A narrow Mods → HUD Apply flow

The standalone preview also offers a Mods button and a focused-canvas
Right Shift shortcut. Its FPS Display and Position changes stay in a
draft until Apply. Cancel and Escape discard the draft and restore
focus. Apply changes the Rust preview for this page session, never the
original `rise.mods` record. Reload therefore re-reads the existing
profile. Original Radio has a configurable native binding when that
bridge is present; only the old Right Shift fallback is represented
here.

Real Chromium verified the shortcut and button, draft isolation,
Cancel/Escape, explicit Apply, unchanged original storage and reload.
The rest of the Mod Menu and native configurable bindings are not
implemented by this slice.
