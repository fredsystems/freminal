# egui Stack Upgrade Assumptions

**Status:** Authoritative reference. Update this file whenever an assumption
below is added, removed, or changed — it is a living checklist, not a
work log.

## Why this file exists

The chrome-caching work (issues #435 and #436) makes the GUI skip re-recording,
re-tessellating, and re-painting the "chrome" (menu bar, tab bar, borders,
overlays) on frames where the chrome provably did not change, while always
freshly rebuilding the terminal band. To do this correctly it relies on a
number of **undocumented, internal behaviours** of the egui stack
(`egui`, `epaint`, `egui_glow`, `egui-winit`) at version **0.38.1**.

These behaviours are not part of any crate's public API contract. A version
bump — even a patch bump — could silently change one of them. The failure mode
is nasty: **no compile error and no ordinary test failure** (only the offscreen
GL pixel harnesses, which run in the `gl-pixel` dev shell, look at pixels at
all), just wrong pixels, ghosted chrome, or stale overlays at runtime.

To contain that risk:

- `egui`, `egui_glow`, and `egui-winit` are **exact-pinned** (`=0.38.1`) in the
  workspace `Cargo.toml`, as a matched set. This is deliberate — do not "clean
  it up" to a caret range.
- `glow` is separately **exact-pinned** at `=0.17.0` because `egui_glow`
  declares `glow = "0.17.0"`. We hand `Arc<glow::Context>` straight to
  `egui_glow::Painter`, so two glow versions in the graph is a _type error_, not
  merely a duplicate dependency. egui has not moved because of its own wgpu
  backend (wgpu 30's `wgpu-hal` pins glow 0.17); that does not bind freminal,
  which has no wgpu crate in its graph. `renovate.json` constrains glow to `<0.18` so
  the group stops proposing an unresolvable bump; lift that constraint only when
  `egui_glow`'s own declared glow requirement moves.
- Renovate is configured so the "egui + windowing stack" group **never
  auto-merges** and requires explicit Dependency-Dashboard approval before a
  bump PR is even opened (see `renovate.json`). Dependabot cargo updates are
  disabled (`open-pull-requests-limit: 0`).
- **Before bumping any crate in the egui stack, walk every row of the table
  below** against the new version's source, and run the pixel-level
  verification: the two offscreen GL pixel harnesses, run in the `gl-pixel`
  dev shell as
  `FREMINAL_REQUIRE_GL=1 xvfb-run -a cargo test -p freminal --features gl-pixel pixel_harness`
  (the renderer) and
  `FREMINAL_REQUIRE_GL=1 xvfb-run -a cargo test -p freminal-windowing --features gl-offscreen`
  (the egui-level `paint_frame` harness,
  `freminal-windowing/src/frame_paint_harness.rs`); without
  `FREMINAL_REQUIRE_GL=1` they skip silently when no GL context exists. Plus a manual visual smoke of every scenario in
  the "Symptom if broken" column that they do not paint (open overlays left
  idle, an OS dark/light switch, a DPI/scale-factor change).

If any assumption no longer holds in the new version, the chrome-cache code
must be adapted (and this file updated) before the bump can land.

## How to use this on a bump

1. Read the new version's source for each `Upstream (0.36.2)` location below
   and confirm the behaviour still holds. Line numbers will drift between
   versions; find the equivalent code, do not trust the line number blindly.

   The fastest reliable method, used for the 0.35.0 → 0.36.1 and
   0.36.1 → 0.36.2 walks: fetch the new crates, extract them, and `diff -u`
   each file named below against the copy already in
   `~/.cargo/registry/src/*/`. A zero-line diff discharges every assumption
   resting on that file at once; anything else you read.
2. For any assumption that changed, fix the corresponding `Our code` site and
   update this table.
3. Run `cargo test --all` (catches the headless-verifiable subset — callback
   ordering, atlas-growth detection logic, the FULL/REPLAY decision, the
   damage composition).
4. Run the pixel-level verification for every "Symptom if broken" scenario. A
   green `cargo test` is **not** sufficient — the load-bearing failures are
   pixel-only.
5. Only then update the exact pins.
6. Record the walk in the verification log at the bottom of this file, so the
   next bump can see what was checked and how.

## The assumptions

Each row: what we rely on, where our code depends on it, the upstream source
that proves it in 0.36.2, and what breaks (visibly) if a bump invalidates it.

### A1 — `paint_primitives` fully re-establishes GL state per call (except FBO)

We split one frame's paint into three sequential `paint_primitives` calls
(head, band, tail). This is only equivalent to one call because
`prepare_painting` re-establishes every piece of managed GL state
(scissor, blend, viewport, program, VAO, EBO, texture unit) at the _start_ of
every call, and again after every callback. The one thing it does **not** reset
is the bound framebuffer — the terminal band's own callbacks are responsible
for restoring that.

- **Our code:** `freminal-windowing/src/egui_integration.rs` (the three
  `paint_primitives` calls in `run_frame`, head/band/tail), and
  `freminal/src/gui/pane_surround.rs`, whose callback leaves its own scissor
  and clear colour set. It also relies on the callback being handed the clip
  rectangle we narrowed to the presented region. The post-processing pass
  (`freminal/src/gui/window_post_pass.rs`, `WindowPostRenderer` in
  `freminal/src/gui/renderer/gpu.rs`) leaves its own viewport set, and relies on
  the scissor test being on, at the callback's clip rectangle, while a callback
  runs: that is what keeps a shader's output inside the terminal area.
- **Upstream (0.36.2):** `egui_glow/src/painter.rs` — `prepare_painting`
  (`~300-349`), called at `paint_primitives` entry (`~405`) and after each
  callback (`~450`). No `bind_framebuffer` anywhere in `prepare_painting`.
- **Symptom if broken:** garbled / mis-clipped / wrongly-blended chrome or
  terminal content; state from the band leaking into chrome paint (or vice
  versa). Multi-pane with an active post-process shader is the sharpest test.

### A2 — `paint_and_update_textures` is set-all then paint then free-all, and each delta is applied exactly once

We do not call `paint_and_update_textures`; we hand-inline its three phases
(apply every `textures_delta.set`, then our three `paint_primitives` calls,
then free every `textures_delta.free`) so the band can be painted separately.
This is only correct if that is exactly what the upstream method does.

Two sub-assumptions, both load-bearing:

1. **Phase order** is set-all → paint → free-all. Unchanged since 0.35.0.
2. **Each delta is consumed exactly once.** Since egui 0.36 this is enforced,
   not merely conventional — see below.

**Changed in 0.36 (upstream #8356, "Prevent accidentally dropping
`TexturesDelta`").** Three things moved at once:

- `TexturesDelta::set` went from an ordered `Vec<(TextureId, ImageDelta)>` to a
  `HashMap<TextureId, SmallVec<[ImageDelta; 1]>>`, and `free` from a `Vec` to a
  `HashSet`. **One texture can now carry several queued deltas.** Cross-texture
  ordering became nondeterministic, which is harmless (textures upload
  independently), but per-texture order is significant and `SmallVec`
  preserves it.
- `TexturesDelta` gained a `Drop` impl that `debug_assert!`s it is empty.
  Iterating the deltas **by reference** therefore panics in debug builds when
  the frame's `FullOutput` falls out of scope. Upstream's own
  `paint_and_update_textures` now takes `&mut` and `drain()`s both halves; ours
  drains to match. `FullOutput::drop_without_applying_deltas()` (or
  `textures_delta.clear()` where the output has been partially moved) is the
  sanctioned escape hatch for a test or bench with no painter.
- `TexturesDelta::push` replaces the queued vector when the incoming delta is
  whole, but _appends_ partial deltas after it. This is what makes A6's
  predicate "any delta is whole" rather than "the delta is whole".

- **Our code:** `freminal-windowing/src/egui_integration.rs` (the
  draining `set_texture` loop, three paints, draining `free_texture` loop in
  `run_frame`; `full_output` is bound `mut` for this). Every painter-less
  `run_ui` in the test/bench suites defuses the drop-bomb explicitly —
  `freminal/src/gui/app_impl.rs`, `freminal/src/gui/frame_drain.rs`,
  `freminal/benches/render_loop_bench.rs`, and this file's own test module.
- **Upstream (0.36.2):** `egui_glow/src/painter.rs` —
  `paint_and_update_textures` (`~356-378`, note the `drain()` on both halves
  and the nested loop over each texture's deltas); `epaint/src/textures.rs` —
  `TexturesDelta` (`~283-345`, the new collection types, `push`, and the `Drop`
  bomb at `~337`); `egui/src/data/output.rs` —
  `FullOutput::drop_without_applying_deltas` (`~74-76`).
- **Symptom if broken:** a texture referenced by a primitive is freed too
  early or uploaded too late — missing glyphs, blank text, or a use-after-free
  crash in the GL layer. If the drop-bomb half regresses (we stop draining), a
  debug build panics at end of frame with "Dropped TexturesDelta with N
  unapplied deltas"; a release build silently leaks the deltas instead, so the
  atlas upload for a newly shaped glyph never reaches the GPU.

### A3 — the background layer drains first and contiguously into `FullOutput.shapes`

The terminal band is captured as a contiguous index range within
`LayerId::background()`'s `PaintList`. We then slice `full_output.shapes` by
that same range. This is valid only because `Order::Background` is drained
first and whole into `full_output.shapes`, AND because freminal never creates a
second `Order::Background` layer (an application-level invariant, not enforced
by egui).

- **Our code:** `freminal/src/gui/app_impl.rs` (`band_shape_start` /
  `band_shape_end` capture); `freminal-windowing/src/egui_integration.rs`
  (the head/band/tail slice of `full_output.shapes`).
- **Upstream (0.36.2):** `egui/src/layers.rs` — `enum Order` (`Background`
  first), `Order::ALL`, `GraphicLayers::drain` (`~213-260`, iterates
  `Order::ALL`, appends into one `Vec`).
- **Symptom if broken:** the band paints at the wrong z-position (under chrome,
  or over overlays), or the sliced range picks up chrome/overlay shapes.
  Guarded partly by the `dedicated_background_layer_hides_contained_widget...`
  regression test.

### A4 — the tessellator never merges callbacks and preserves their order

Each `Shape::Callback` becomes its own `Primitive::Callback`, never fused into
an adjacent mesh, in input order. This keeps the band's pre-clear /
per-pane / post-shader GL callbacks contiguous and correctly ordered across the
split. The parallel (rayon) tessellation path both excludes callbacks and is
not compiled (rayon is not in the dependency graph — only `criterion`'s dev
dependency pulls a `rayon` we never build against).

- **Our code:** `freminal/src/gui/app_impl.rs` (pre-clear, post-shader
  callbacks), `freminal/src/gui/terminal/widget.rs` (per-pane callback); test
  `band_gl_callbacks_stay_contiguous_and_ordered_across_the_split` in
  `freminal-windowing/src/egui_integration.rs`.
- **Upstream (0.36.2):** `epaint/src/tessellator.rs` —
  `tessellate_clipped_shape` callback branch (`~1375-1394`), the
  `Primitive::Callback(_) => true` merge-break, the sequential
  `tessellate_shapes` loop (`~2230`), and the rayon `should_parallelize`
  callback exclusion (`~2287`, `#[cfg(feature = "rayon")]`).
- **Symptom if broken:** the offscreen-FBO round-trip (pre-clear then panes
  then post-shader) is reordered or split — shader post-processing renders
  wrong, or panes draw into the wrong target.

### A5 — glyph UVs are normalized by the live atlas size at tessellate time

`ctx.tessellate` normalizes each glyph's UV by the font atlas size current at
the moment of the call, and bakes that into the mesh vertex. A mesh tessellated
before the atlas grows therefore holds stale UVs. This is the entire premise of
the atlas-resize self-heal (A6).

- **Our code:** `freminal-windowing/src/egui_integration.rs` (the REPLAY
  atlas-grow self-heal re-tessellating cached chrome shapes); test
  `atlas_growth_invalidates_cached_text_uvs_and_retessellation_fixes_it`.
- **Upstream (0.36.2):** `egui/src/context.rs` — `tessellate` (`~2757-2795`,
  reads `texture_atlas.size()` fresh, builds a new `Tessellator`);
  `epaint/src/tessellator.rs` — `tessellate_text` UV normalization by
  `font_tex_size` (`~2029-2030`).
- **Symptom if broken:** cached chrome text shows garbled / wrong glyphs after
  a new glyph or larger font grows the atlas mid-session.

### A6 — atlas growth always yields a whole-upload delta on the font atlas

Detecting "cached chrome UVs may be stale" is done by watching for a
whole-texture upload (`ImageDelta::is_whole()` / `pos: None`) on
`TextureId::default()`. This is sound _and complete_ only because the atlas
never relocates already-allocated glyphs and only marks the whole image dirty
on a resize/recreate — so there is no way for existing UVs to become stale
without a whole-upload delta.

**The predicate is "ANY delta for the font atlas is whole."** Since egui 0.36
(#8356, see A2) `TexturesDelta::set` holds a _vector_ of deltas per texture, and
`TexturesDelta::push` only collapses that vector when the incoming delta is
whole — partials pushed afterwards are appended. A frame that resizes the atlas
and then allocates further glyphs into the resized atlas therefore leaves
`[whole, partial, …]`. Reading only one delta per texture (the natural shape of
the pre-0.36 predicate, when `set` was a flat ordered `Vec`) would miss that
frame's growth, skip the self-heal, and garble cached chrome text with no
visible cause. Pinned by
`atlas_grew_true_when_a_partial_is_queued_after_the_whole_upload` and its
negative twin.

- **Our code:** `freminal-windowing/src/egui_integration.rs` — the
  `atlas_grew` helper.
- **Upstream (0.36.2):** `epaint/src/texture_atlas.rs` — `allocate`
  (`~220-263`, forward-only cursor, never repositions), `resize_to_min_height`
  (sets `dirty = Rectu::EVERYTHING`), `take_delta` (turns `EVERYTHING` into
  `ImageDelta::full`); `epaint/src/image.rs` — `ImageDelta::is_whole`
  (`~493-495`), `ImageDelta::full` sets `pos: None` (`~474-480`).
- **Symptom if broken:** if a future atlas repacks/relocates glyphs with a
  _partial_ delta, `atlas_grew` misses it and cached chrome text garbles with
  no self-heal. This is the most dangerous assumption to lose — re-read
  `allocate` carefully on any bump.

### A7 — `TextureId::default()` is the font atlas for the Context's lifetime

`TextureId::default() == TextureId::Managed(0)` is the font atlas, allocated
first and stable for the whole `Context` lifetime. A6's detector keys on it.

- **Our code:** `freminal-windowing/src/egui_integration.rs` — `atlas_grew`.
- **Upstream (0.36.2):** `egui/src/context.rs` —
  `WrappedTextureManager::default` (`~73-91`, allocates the font texture first
  with an `assert_eq!(font_id, TextureId::default())`);
  `epaint/src/textures.rs` — `TextureManager::alloc` doc (`~24-28`).
- **Symptom if broken:** `atlas_grew` watches the wrong texture; either never
  self-heals (garbled chrome text) or self-heals spuriously (wasted work).

### A8 — `ctx.graphics()` is readable mid-frame and reflects the live layers

We read the background layer's shape count mid-`update` (inside the `run_ui`
closure) to bracket the band range. This works because `ctx.graphics()` /
`graphics_mut()` operate on the live per-viewport `GraphicLayers` that
`end_pass` later drains.

- **Our code:** `freminal/src/gui/app_impl.rs` — `band_shape_start` /
  `band_shape_end` captures via `ctx.graphics(...)`.
- **Upstream (0.36.2):** `egui/src/context.rs` — `graphics` / `graphics_mut`
  (`~971-981`), and `end_pass` draining `viewport.graphics` (`~2617-2619`).
- **Symptom if broken:** the band range is captured against the wrong or an
  empty layer set — the band is mis-sliced (blank terminal or duplicated
  chrome).

### A9 — child Uis inherit the parent painter's layer; top-level Ui defaults to background

The REPLAY path builds the band's `Ui` directly at a cached rect; the FULL path
uses the `CentralPanel`'s child `Ui`. Both must land in `LayerId::background()`.
A top-level `Ui::new` with no explicit layer defaults to `background()`, and
`new_child` / `scope_builder` inherit the parent painter's layer unless
overridden.

- **Our code:** `freminal/src/gui/app_impl.rs` — the root Ui construction and
  the REPLAY `band_ui` construction (explicit `.layer_id(background())`).
- **Upstream (0.36.2):** `egui/src/ui.rs` — `Ui::new`
  (`layer_id.unwrap_or_else(LayerId::background)`, `~124`), `Ui::new_child`
  (`~224-231`, clones parent painter, only overrides layer if the builder
  supplies one).
- **Symptom if broken:** REPLAY-frame band shapes land in a different layer
  than FULL-frame band shapes — z-order / hit-test divergence between the two
  frame kinds.

### A10 — `repaint_delay` is one shared per-viewport field

The FULL/REPLAY decision cannot use a literal `repaint_delay == Duration::MAX`
gate, because `ctx.request_repaint_after` (which freminal calls every frame for
cursor blink) writes the _same_ per-viewport `repaint_delay` field that
egui-internal animations do. So we gate on `repaint_delay >=
terminal_requested_delay` (our own request) instead — i.e. "nothing other than
our own blink/content scheduling wants an earlier wake."

- **Our code:** `freminal-windowing/src/egui_integration.rs` —
  `chrome_repaint_settled`; `freminal/src/gui/app_impl.rs` —
  `shortest_repaint_delay` / `request_repaint_after` /
  `take_terminal_requested_delay`.
- **Upstream (0.36.2):** `egui/src/context.rs` — `request_repaint_after`
  effect writes `viewport.repaint.repaint_delay` (`~158-159`); the same field
  is read into `ViewportOutput.repaint_delay` (`~2719`); egui-internal
  scheduling writes it too (`~111`, `~113`).
- **Symptom if broken:** either REPLAY never fires while the cursor blinks
  (the optimization does nothing on the headline idle case), or REPLAY fires
  when an egui chrome animation still wants to run (stale chrome). If the field
  semantics change, revisit the whole `chrome_repaint_settled` gate.

### A11 — cross-layer hit-test "hidden" rule forces the band into the background layer

egui hides a widget from hover/click/drag if a _later_ widget on a
_different layer_ fully contains its rect. This is exactly why the terminal band
must stay in the shared background layer rather than a dedicated one: the
`CentralPanel`'s content-area widget (background layer) contains every band
widget, and a dedicated band layer would let hash-ordered layer tie-breaking
hide the gutter-hover / interaction widgets.

- **Our code:** `freminal/src/gui/app_impl.rs` — the 436.2a index-range
  approach (band stays in background layer); regression tests
  `same_layer_widget_is_not_hidden_by_containing_widget` and
  `dedicated_background_layer_hides_contained_widget_cross_layer`.
- **Upstream (0.36.2):** `egui/src/hit_test.rs` — the hidden-rule loop
  (`~143-151`: `contains_rect(...) && current.layer_id != next.layer_id =>
  hidden.insert(...)`). Note that 0.36 added a filter _upstream of_ this loop
  (`egui/src/context.rs`, `begin_pass`: layers are now collected through
  `memory.areas().is_interactable(layer_id)`, so non-interactable areas are
  click-through and never reach the hit-test). That narrows which layers are
  considered but does not change the rule this assumption rests on; both
  regression tests below still pass unchanged.
- **Symptom if broken:** if the rule is removed or changed, the "band must stay
  in background layer" constraint may relax — but do not rely on that; the
  regression tests pin the current behaviour. If they fail on a bump, the
  band-layer strategy needs re-evaluation.

### A12 — RETIRED (Task 124.5): the FULL/REPLAY chrome-input gate no longer exists

**This assumption is retired. Do not re-verify it on an egui bump; there is
nothing left for it to constrain.**

It documented the FULL/REPLAY input gate — specifically that `egui-winit`
returns `EventResponse { repaint: true }` for `ScaleFactorChanged`, and the
`RedrawRequested` carve-out that stopped the gate disqualifying
`ChromeMode::Replay` on every frame (121.8's finding that the whole
chrome-cache subsystem had been inert since #436 landed).

**Task 124 subtask 124.5 deleted the chrome cache**, on the maintainer's
decision: `ChromeMode::Replay` skipped _constructing_ chrome widgets while
egui resolves hit-testing against the previous frame's widget set, so unbuilt
widgets were uninteractable — that shipped as a tab-click and pane-border-drag
regression in 0.12.0-beta.7, and the subsystem had been disabled by default
since 121.32. With it went `ChromeMode`, `is_unconditional_chrome_input`,
`should_set_chrome_input_pending`, `chrome_input_pending` and the two unit
tests this entry named as its detection mechanism.

Retained as a retired entry rather than deleted, because 124.15 recorded that
the _sound_ version of this optimisation — cache the tessellated output while
still constructing the widgets — remains available to anyone who wants the
measured ~8% back. **If that is ever built, this assumption comes back**, and
the `RedrawRequested` carve-out is the specific trap it must not re-fall into:
the event that drives every frame set the flag that disqualified every frame,
and it went unnoticed for the entire life of #436.

Note that **A13 was not retired with it.** A13 constrains the physical→logical
pointer hit-test, which survives 124.5 with live callers and is still
load-bearing — see A13.

### A13 — egui `pixels_per_point` equals winit `scale_factor` (zoom is off)

**Still live after 124.5.** The chrome _cache_ is gone, but the region-aware
pointer hit-test it was introduced alongside (#436.8) is not: it also feeds
`pointer_motion_needs_repaint`'s `chrome_interactive` term (Task 121's
pointer-motion repaint suppression) and `stage_frame_damage`'s
`pointer_over_chrome`, so `is_chrome_interactive_at` and
`point_in_chrome_rects` both survive with real callers.

The hit-test compares the physical cursor position against chrome rects
captured in egui **logical points**. It converts physical to logical by
dividing by `window.scale_factor()`. This is only correct while
egui's own `pixels_per_point()` equals `window.scale_factor()` — i.e. while
egui's zoom factor is exactly `1.0` (egui-winit computes
`pixels_per_point = scale_factor * ctx.zoom_factor()`). Freminal guarantees
this by setting `Options::zoom_with_keyboard = false` and never calling
`Context::set_zoom_factor`.

- **Our code:** `freminal-windowing/src/event_loop.rs` —
  `physical_to_logical_pos` (divides by `window.scale_factor()`);
  `freminal/src/gui/rendering.rs` — `options.zoom_with_keyboard = false`.
- **Upstream (0.36.2):** `egui-winit/src/lib.rs` — `pixels_per_point(ctx,
  window) = window.scale_factor() * ctx.zoom_factor()`; egui zoom is driven
  only by `egui::gui_zoom::zoom_with_keyboard` (gated on the option) or an
  explicit `set_zoom_factor`.
- **Second consumer (cleanup 148.C4):**
  `freminal-windowing/src/monitor_size.rs` converts the monitor's physical size
  to the logical `ViewportInfo::monitor_size` by dividing by
  `window.scale_factor()`, mirroring egui-winit's `update_viewport_info`
  (which divides by `pixels_per_point`). It rests on the same zoom-is-off
  equality; if zoom is ever enabled, derive that divisor from
  `ctx.pixels_per_point()` too.
- **Symptom if broken:** if egui zoom is ever enabled, the pointer gate divides
  by the wrong factor and silently misclassifies chrome as terminal — pointer
  interaction with chrome (menu/tab/border) stops forcing FULL, so chrome can
  go stale under live interaction. No test catches this (the pure-fn tests only
  exercise the conversion math, not the zoom invariant). Fix: derive the
  divisor from `ctx.pixels_per_point()` instead of `window.scale_factor()`.

### A14 — `RawInput::focused` is set only by `WindowEvent::Focused` and survives `take`

Task 127 draws a hollow, non-blinking cursor when the window is unfocused,
reading `ui.input(|i| i.focused)`. egui-winit starts every `State` with
`focused: false` ("winit will tell us"), so freminal seeds it from
`window.has_focus()` right after creating the state (127.C1). The seed is
only correct while nothing else overwrites the field before the first real
focus event.

- **Our code:** `freminal-windowing/src/egui_integration.rs` —
  `seed_initial_focus` / `InitialWindowFocus`, called in `EguiState::new`.
- **Upstream (0.36.2):** `egui-winit/src/lib.rs` — `State::new` initialises
  `RawInput { focused: false, .. }` (~148-150); `egui_input_mut` is public
  (~253); only the `WindowEvent::Focused` arm writes `egui_input.focused`
  (~427-437). `egui/src/data/input/raw_input.rs` — `RawInput::take` keeps
  `focused: self.focused` (~140).
- **Symptom if broken:** a new window draws a hollow cursor (and does not
  blink) until the window manager sends a focus change. Cosmetic; no test
  catches it end to end (the unit tests cover only the seeding helper).

### A15 — the workspace `egui-winit` / `winit` feature lists are hand-copied defaults

Both crates are declared with `default-features = false` and an explicit feature
list in the workspace `Cargo.toml` (#530), because `egui-winit`'s defaults
forward `winit/default`, which enables `wayland-csd-adwaita` -> `ab_glyph` ->
`ttf-parser` (unmaintained, RUSTSEC-2026-0192). `egui-winit`'s list is its
`[features] default` set minus `winit/default`; `winit`'s list is its
`[features] default` set with `wayland-csd-adwaita` swapped for
`wayland-csd-adwaita-notitle`. Cargo does not warn when a bump adds a feature to
either upstream default set, so a newly-default feature is silently dropped
until someone notices the missing behaviour.

- **On every `egui-winit` or `winit` bump:** re-diff the new version's
  `[features] default` lists against the workspace `Cargo.toml` explicit lists
  and carry any newly-default feature over. The only deliberate omissions are
  `winit/default` and `wayland-csd-adwaita`, which reintroduce `ttf-parser`
  (#530). Confirm with `cargo tree -i ttf-parser` that it is still absent from
  the graph.
- **`harfrust` rides with this stack.** It is held to the 0.15 line `epaint`
  declares (`renovate.json` constrains it to `<0.16`) so `read-fonts` and
  `font-types` stay a single copy shared with egui's text layout. On an egui
  bump, read the new `epaint`'s declared `harfrust` requirement and bump the
  workspace `harfrust` in lockstep, then re-run the shaping golden tests
  (`golden_bundled_shaping_output_is_pinned` and
  `golden_extended_bundled_shaping_matches_rustybuzz` in
  `freminal/src/gui/shaping.rs`). Raise the `<0.16` constraint only when
  `epaint`'s own requirement moves.
- **`clipboard` is the one deliberate omission among the `egui-winit`
  features, besides `winit/default`.** It is off because freminal owns copy,
  paste and PRIMARY itself (`freminal-clipboard`, wired in
  `freminal-windowing`). With it off, egui-winit's `Clipboard` is an in-memory
  `String` stub, and nothing enables its `arboard`, `smithay-clipboard` or
  `arboard?/wayland-data-control` dependencies (freminal's own arboard
  dependency enables `wayland-data-control` for the Wayland fallback). The
  clipboard design relies on these stub behaviours:
  - `get()` returns the stub's string, `get_primary_text()` returns `None`
    and `set_primary_text` does nothing, so egui-winit never pushes
    `Event::MiddleClickPaste`, and a paste shortcut with an empty stub
    produces no event and consumes the key;
  - the stub becomes non-empty only if an `OutputCommand::CopyText` reaches
    `handle_platform_output`, which is why `route_clipboard_commands` removes
    every `CopyText` and `TextSelectionSettled` from `PlatformOutput::commands`
    first;
  - `set_clipboard_shortcuts(false)` is honoured during
    `State::on_window_event`, which is how freminal's own paste interception
    keeps egui-winit's shortcut from also firing
    (`with_clipboard_shortcuts_off`).
- **On a bump, also confirm** that the `clipboard` feature of the new
  `egui-winit` is still off in the workspace `Cargo.toml`, that
  `cargo tree -i smithay-clipboard` is empty, that
  `cargo tree -i wl-clipboard-rs` shows only arboard as its parent, and that
  the stub still behaves as above (`egui-winit/src/clipboard.rs`, the
  no-feature `get`, `set_text`, `get_primary_text` and `set_primary_text`
  bodies; `egui-winit/src/lib.rs`, the middle-press PRIMARY read and the
  paste-shortcut arm).
- **Our code:** workspace `Cargo.toml` (`egui-winit` and `winit` entries and
  their comments); `renovate.json` (`harfrust` `allowedVersions`);
  `freminal/src/gui/shaping.rs` (golden tests);
  `freminal-windowing/src/egui_integration.rs` (`route_clipboard_commands`,
  `with_clipboard_shortcuts_off`).
- **Upstream (0.38.0):** `egui-winit/Cargo.toml` `[features] default`;
  `winit/Cargo.toml` `[features] default` (winit 0.30.x); `epaint/Cargo.toml`
  `harfrust` dependency; `egui-winit/src/clipboard.rs` (the stub, `:27`);
  `egui-winit/src/lib.rs` (middle-press PRIMARY read `:900-909`; clipboard
  shortcuts `:1141-1165` and `:1558-1574`).
- **Symptom if broken:** a dropped default feature disables behaviour with no
  compile error (for example X11 or Wayland support or link handling); a
  stub that no longer returns the stub's string, or a newly default
  `clipboard` feature, puts a second clipboard (a per-window smithay worker)
  back beside freminal's own, with its wakes and its stale pastes; re-adding `winit/default` or `wayland-csd-adwaita` silently
  restores `ttf-parser` to the graph and fails `cargo deny`; a `harfrust` bump
  past `epaint`'s line duplicates `read-fonts` or changes shaping output.

### A16 — winit 0.30's Wayland loop swallows a wake that yields no winit event under `ControlFlow::Wait`, but runs `about_to_wait` under `WaitUntil`

The Wayland guest clipboard shares winit's `wl_display` but has its own event
queue. The compositor events that reach only that queue (another client's
`wl_data_source.send`, a `cancelled`, a selection change pushed while freminal
is focused) make the display fd readable and so wake winit's loop, but they
produce no winit event. If the loop ran no application callback for that wake,
an idle freminal would never serve another client's paste, and a copy made in
freminal would hang every `wl-paste` until the next input event. The design
relies on the loop's behaviour for that wake:

- under `ControlFlow::Wait` the wake is swallowed (no callback runs);
- under any `ControlFlow::WaitUntil` the same wake runs `about_to_wait`, where
  `Clipboard::dispatch` serves the guest's queue.

So `idle_control_flow` returns `WaitUntil(now + 1 h)` when the backend is the
Wayland guest and no repaint deadline is pending. The deadline is re-armed on
every pass and is never meant to fire. Every other backend (X11, macOS,
Windows, and arboard on Wayland) keeps `Wait`. Keyboard enter, which carries
the selection offer, also reaches winit's own keyboard, and `EventLoopProxy`
sends set the loop's "dispatched events" flag, so read completions and focus
changes are served under either flow; only the guest-only events above depend
on this.

- **Our code:** `freminal-windowing/src/clipboard.rs` (`idle_control_flow`,
  `FAR_WAKE`, the named tests next to them) and the call from the event loop's
  `update_control_flow`.
- **Upstream (winit 0.30.13):**
  `src/platform_impl/linux/wayland/event_loop/mod.rs`, in
  `poll_events_with_timeout` (about `:260-329`): each pass calls calloop
  `dispatch(timeout)` once; when the pass yields no winit event the start cause
  is `WaitCancelled` and `dispatched_events` is false; the loop then
  `continue`s, without calling the application, **only when `timeout` is
  `None`** (about `:317-323`). `run_app` pumps with `None` only under `Wait`.
  `EventLoopProxy` sends set `dispatched_events` (about `:126-134`).
- **Regression test:** `cargo xtask test-wayland`, run as
  `nix develop .#wayland-test --command cargo xtask test-wayland` (the
  `wayland-test` dev shell provides headless sway, `wtype` and `wl-clipboard`),
  which runs `freminal-windowing/tests/wayland_clipboard.rs`. The case that
  guards this assumption is the idle copy: copy from freminal, leave the loop
  idle under the production control flow, and require `wl-paste` to return the
  text within 2 s, for CLIPBOARD and for PRIMARY. It was checked to fail when
  `idle_control_flow` is forced to `Wait` for the guest (`wl-paste did not
  finish within 2s`). The same file also runs a foreign paste. The CI job is
  `.github/workflows/wayland-test.yml` (advisory, dispatched like
  `gl-pixel.yml`). The unit tests in `clipboard.rs` pin the decision, not the
  winit behaviour, so only the live test can detect a change in winit.
- **On a winit bump:** read `poll_events_with_timeout` in the new Wayland event
  loop and confirm the `continue`-only-when-`timeout.is_none()` condition and
  the `dispatched_events` handling still hold, then run
  `cargo xtask test-wayland` and require the idle-copy case to pass. If winit
  starts running `about_to_wait` under `Wait` as well, the far deadline
  becomes unnecessary and the control flow can be simplified; if the wake is
  swallowed even under `WaitUntil`, the guest needs another idle-serve
  mechanism (a helper thread that wakes the loop through `EventLoopProxy`,
  which costs the wakes this design removes) before the bump can land.
- **Symptom if broken:** `wl-paste` (or any other client's paste) of text copied
  in an idle freminal hangs until freminal receives some other event, on
  every Wayland compositor. Another client's paste works while freminal is
  busy repainting, so manual testing while typing hides it.

### A17 — egui text-edit state marks a text field, and the interaction snapshot is from the last pass

Pastes into egui text fields are bound to their target field (the clipboard
read is asynchronous, so the field is recorded with the request and the paste
is dropped if the target changed). Two readings of egui state decide the
target, and neither is a documented contract:

- a widget is a text field exactly when egui holds `TextEditState` for its id
  (`TextEditState::load(ctx, id).is_some()`); this is the rule
  `Context::text_edit_focused` itself uses, applied here to an arbitrary id;
- `Context::interaction_snapshot` (`contains_pointer`) and `Memory::focused`
  describe the last completed pass, so the target can be one frame old, and a
  middle-click paste is inserted by the text edit that contains the pointer.

- **Our code:** `freminal-windowing/src/egui_integration.rs`
  (`focused_text_edit`, `text_edit_under_pointer`, `focused_widget`) and the
  paste guards in `freminal-windowing/src/paste.rs`.
- **Upstream (egui 0.38):** `TextEditState::load`, `Context::text_edit_focused`,
  `Context::interaction_snapshot`, `Memory::focused`; and `TextEdit`'s handling
  of `Event::MiddleClickPaste` (`text_edit/builder.rs`), which inserts at the
  pointer when `response.contains_pointer()`.
- **Regression tests:** the text-field and middle-click tests in
  `freminal-windowing/src/paste.rs` (for example
  `a_text_field_paste_is_delivered_while_the_same_field_has_focus` and
  `only_a_middle_press_with_a_focused_field_under_the_pointer_and_primary_reads`)
  drive the decision through a fake window; they do not exercise egui itself,
  so on a bump re-read the upstream functions above.
- **What to check on a bump:** that `text_edit_focused` still means "the
  focused id has `TextEditState`", that `TextEdit` still stores that state for
  every text field, and that `MiddleClickPaste` is still consumed by the field
  under the pointer rather than the focused one.
- **Symptom if broken:** a paste into a Settings text field is dropped, or
  lands in a different field or the terminal; a middle-click paste does
  nothing over a field.

### A18 — an `Area` is drawn from last frame's size and reports a rect made from the new one

The search bar is presented as a bounded region, so its damage rect must cover
what it painted. egui lays an `Area`'s content out from the size stored last
frame, then stores the new size and reports a rect built from it with the same
pivot position. For any pivot but `LEFT_TOP`, the reported rect is not where
the content was drawn on a frame that changes its size. egui asks for another
frame only after a sizing pass, so the misplaced frame stays up.

freminal therefore ignores the `Area`'s rect for damage. It relies on two things:

- the inner `Frame`'s response rect **is** where the frame was drawn;
- the `Area`'s reported rect is where the _next_ frame will draw it, so a
  difference between the two means that a follow-up frame is needed. The
  exception is an area that egui holds inside the window (a pane narrower than
  the bar): `Area::begin` moves it back, so the follow-up changes nothing. It
  still happens only once per change of size.

egui itself draws two frames for each immediate repaint request, the second to
settle (`egui/src/context.rs`), so a resize costs two frames, not one.

- **Our code:** `freminal/src/gui/search.rs` (`show_search_bar`,
  `expand_by_shadow_margin`).
- **Upstream (egui 0.38.1):** `egui/src/containers/area.rs` —
  `AreaState::left_top_pos` (`pivot_pos - factor * size`), `Area::begin`,
  `Prepared::content_ui` (`max_rect` from the old size) and `Prepared::end`
  (the new size, the reported rect, and `request_repaint` only after a sizing
  pass); `egui/src/containers/frame.rs` — `Prepared::end`, for the `Frame`
  response; `epaint/src/shadow.rs` — `Shadow::margin`, negative on the sides
  the shadow is offset away from.
- **Regression tests:** the tests in `freminal/src/gui/search.rs` that compare
  the painted shapes' bounds with `paint_rect`, settled and on a resize, and
  the ones on the follow-up frame. They drive egui itself, so they do detect a
  change here.
- **What to check on a bump:** run those tests, and read `Prepared::end`. If
  egui starts to report the drawn rect, the comparison no longer asks for the
  follow-up frame, and the resize test fails. If it starts to ask for that
  frame itself, ours is redundant and can go.
- **Symptom if broken:** a strip of the search bar's old border stays on screen
  after its counter changes width, or its right end is cut off, until the
  terminal scrolls.

## What is NOT covered here

Behaviours that _are_ part of a stable public API (e.g. `Context::run_ui`,
`Context::tessellate` signatures, `PaintCallback` shape) are not listed — a
version bump that changes those is a compile error and needs no special
checklist. This file is only for the silent, undocumented, internal behaviours.

## Verification log

One entry per bump. Record what was checked and how, so the next bump can tell
a genuine re-verification from a rubber stamp.

### 0.38.0 → 0.38.1

Method: extracted the 0.38.0 and 0.38.1 `egui`, `egui_glow`, `egui-winit`,
`epaint`, `emath`, `ecolor` and `epaint_default_fonts` crates from crates.io and
ran `diff -rq` over each pair (excluding `.cargo_vcs_info.json`,
`Cargo.toml.orig` and `Cargo.lock`), then `diff -u` on every file that differed
and on the seven `Cargo.toml` files. Only four source files changed; every
`Cargo.toml` differs by version lines alone. Every file named in the assumption
rows was compared directly (the rows' `Upstream` line references were not
re-measured; find the equivalent code by name).

| File                                    | Diff                                                                         | Assumptions discharged |
| --------------------------------------- | ---------------------------------------------------------------------------- | ---------------------- |
| `egui_glow/src/painter.rs`              | identical                                                                    | A1, A2                 |
| `epaint/src/textures.rs`                | identical                                                                    | A2                     |
| `egui/src/data/output.rs`               | identical                                                                    | A2                     |
| `egui/src/layers.rs`                    | identical                                                                    | A3                     |
| `epaint/src/tessellator.rs`             | identical                                                                    | A4, A5                 |
| `egui/src/context.rs`                   | identical                                                                    | A5, A7, A8, A10, A17   |
| `epaint/src/texture_atlas.rs`           | identical                                                                    | A6 (upstream half)     |
| `epaint/src/text/glyph_atlas.rs`        | identical                                                                    | A6                     |
| `epaint/src/image.rs`                   | identical                                                                    | A6 (delta half)        |
| `egui/src/ui.rs`                        | identical                                                                    | A9                     |
| `egui/src/hit_test.rs`                  | identical                                                                    | A11                    |
| `egui/src/data/input/raw_input.rs`      | identical                                                                    | A14                    |
| `egui-winit/src/clipboard.rs`           | identical                                                                    | A15                    |
| `egui/src/widgets/text_edit/builder.rs` | identical                                                                    | A17                    |
| `egui/src/widgets/text_edit/state.rs`   | identical                                                                    | A17                    |
| `egui/src/memory/mod.rs`                | identical                                                                    | A17                    |
| `egui-winit/src/lib.rs`                 | doc comments only (`create_window`, `apply_viewport_builder_to_window`)      | A13, A14, A15          |
| `egui/src/response.rs`                  | doc comment on `interact_pointer_pos` only                                   | none                   |
| `emath/src/lib.rs`                      | `round_to_decimals` early return for 1074 or more places, plus a test        | none                   |
| `epaint/src/text/font_face.rs`          | hinting engine and glyph styles cached; monochrome `EBDT` strikes not colour | none                   |

Outcome: **all live assumptions held unchanged** (A12 stays retired). A16 rests
on winit 0.30.13, which did not move. Notes:

- **A13, A14.** `egui-winit/src/lib.rs` changed in doc comments and one
  comment only; `pixels_per_point`, `State::new` and the `Focused` arm are
  untouched.
- **A15.** egui-winit's `[features] default` set (`clipboard`, `links`,
  `wayland`, `winit/default`, `x11`) is unchanged, so the explicit list stands,
  and `clipboard` is still off in the workspace. `egui_glow` 0.38.1 still
  declares `glow = "0.17.0"`. `epaint` 0.38.1 still declares `harfrust` 0.15.0
  and `skrifa` 0.49.0, so the `<0.16` `harfrust` hold stands.

Behaviour changes outside the table, checked against freminal:

- `epaint/src/text/font_face.rs` now keeps the hinting `Engine` (and, for the
  auto-hinter, the font's `GlyphStyles`) beside the `HintingInstance` and
  reuses it when the instance is reconfigured, instead of letting skrifa
  recompute the styles on every size change. This changes the cost of
  rasterising egui chrome text at mixed sizes, not its output, and no
  assumption rests on it.
- The same file no longer counts monochrome `EBDT` bitmap strikes as colour
  glyphs, so they are tinted with the text colour. It is behind egui's
  `color_fonts` feature, which freminal does not enable.
- `emath::round_to_decimals` returns its input unchanged for 1074 or more
  decimal places instead of overflowing the formatter precision. freminal
  does not call it directly.

A15 graph checks, run with `--target all`: `cargo tree -i ttf-parser` and
`cargo tree -i smithay-clipboard` both report no matching package, and
`cargo tree -i wl-clipboard-rs` shows `arboard` as its only parent
(`arboard` then `freminal-clipboard`).

Pixel verification: both offscreen harnesses pass under `FREMINAL_REQUIRE_GL=1`
in the `gl-pixel` dev shell with `xvfb-run`: the `freminal` `pixel_harness`
tests (55 passed) and `freminal-windowing` with `gl-offscreen` (424 passed,
including the `frame_paint_harness` and `gl_context_offscreen` tests), and
`cargo xtask check-gl-pixel` is clean. The manual smoke of the scenarios the
harnesses do not paint (overlays left idle, an OS theme switch, a scale-factor
change, multi-pane with a post-process shader) is still outstanding: this lane
could not open windows, so the maintainer runs it before the bump merges.

### 0.37.0 → 0.38.0

Method: downloaded the 0.37.0 and 0.38.0 `egui`, `epaint`, `egui_glow` and
`egui-winit` crates from crates.io and `diff -u`'d every file named in the
table above, plus `epaint/src/text/glyph_atlas.rs` (A6 since 0.37) and the
four crates' `Cargo.toml`. The rows' `Upstream (0.36.2)` line references were
not re-measured; find the equivalent code by name.

| File | Diff | Assumptions discharged |
| --- | --- | --- |
| `egui_glow/src/painter.rs` | new `Primitive::Clear` arm; `ColorImage` accessors | A1, A2 |
| `epaint/src/textures.rs` | `TextureMeta::size` → `resolution` only | A2 |
| `egui/src/data/output.rs` | new `PlatformOutput::embedded_views` | A2 |
| `egui/src/layers.rs` | new `painted_layer_ids`; `Order`, `drain` identical | A3 |
| `epaint/src/tessellator.rs` | `Shape::Clear`; it breaks mesh merging like a callback | A4, A5 |
| `egui/src/context.rs` | fonts created lazily; `tessellate` reads `resolution()` | A5, A7, A8, A10 |
| `epaint/src/texture_atlas.rs` | resize moved to `ColorImage::grow_to_min_height` | A6 (upstream half) |
| `epaint/src/text/glyph_atlas.rs` | `size` → `resolution()` only | A6 |
| `epaint/src/image.rs` | `ColorImage` fields private, `size` → `resolution` | A6 (delta half) |
| `egui/src/ui.rs` | `delayed_highlight`, `scope_dyn_shrunk`; layer logic unchanged | A9 |
| `egui/src/hit_test.rs` | imports only | A11 |
| `egui-winit/src/lib.rs` | IME cursor-area resend, `Moved` repaint, refresh rate | A13, A14 |
| `egui/src/data/input/raw_input.rs` | identical | A14 |

Outcome: **all live assumptions held unchanged** (A12 stays retired). Notes:

- **A4.** The new `Shape::Clear` becomes its own `Primitive::Clear` and, like
  a callback, never merges into an adjacent mesh. Callbacks are still emitted
  one primitive each, in order. freminal emits no `Shape::Clear`.
- **A6.** `allocate` still moves a forward-only cursor. Growing the atlas now
  goes through `ColorImage::grow_to_min_height`, which has the same doubling
  loop and still sets `dirty = Rectu::EVERYTHING`, so growth is still a
  whole-image delta. `ImageDelta::full` still sets `pos: None`, and
  `is_whole` still tests it.
- **A7.** `WrappedTextureManager::default` still allocates the font texture
  first and asserts it is `TextureId::default()`.
- **A8, A10.** `graphics` / `graphics_mut`, the `end_pass` drain and the shared
  per-viewport `repaint_delay` are unchanged. `Context::fonts` no longer
  panics before the first pass (it creates the fonts on demand), which no
  assumption rests on.
- **A13, A14.** `pixels_per_point` is still `scale_factor * zoom_factor`;
  `State::new` still starts with `focused: false`, and only the `Focused` arm
  writes it.
- **A15.** egui-winit's `[features] default` set is unchanged, so the explicit
  list stands. `egui_glow` 0.38 still declares `glow = "0.17.0"` and
  `winit = "0.30.13"`; `glutin`, `glutin-winit` and `raw-window-handle` are
  unchanged. `epaint` 0.38 declares `harfrust` 0.15 and `skrifa` 0.49 (both on
  `read-fonts` 0.46), so the workspace `harfrust` moved to 0.15.0 and the
  `renovate.json` hold to `<0.16` (harfrust 0.16 needs `read-fonts` 0.47).
  `swash` 0.2.10 caps `skrifa` at 0.44, so it now keeps its own older
  `skrifa` / `read-fonts` copy; freminal's shaping and egui's text layout still
  share one. `ttf-parser` is still absent.

Behaviour changes outside the table, checked against freminal:

- egui-winit no longer requests a repaint for `WindowEvent::Moved`.
  freminal handles `Moved` itself in `freminal-windowing/src/event_loop.rs`
  (geometry, monitor-size refresh, PTY frame interval), none of which needs a
  frame, and the monitor size is consumed only when a frame runs.
- egui-winit now fills `ViewportInfo::monitor_refresh_rate` in
  `update_viewport_info`, which freminal does not call; freminal reads the
  refresh rate itself (`freminal-windowing/src/monitor_size.rs`).
- egui-winit now resends the IME cursor area only when it changed or the IME
  may have lost it (focus gained, `Ime::Enabled`, IME re-allowed).
- `Primitive::Clear` sets `glClearColor` and a scissor that
  `prepare_painting` does not reset (an A1 nuance). Only `EmbeddedView` emits
  `Shape::Clear`; freminal uses no embedded views and emits none.
- New delayed hover-highlight animations (panel and window resize lines,
  scroll areas) call `request_repaint_after_secs`: another egui-internal
  writer of the shared `repaint_delay` beside those A10 names.
- Debug builds record every `Id` source in a global map
  (`id_source::end_pass`); release builds are unaffected.
- `UiBuilder::sizing_pass` is no longer OR-ed with the parent's value; a child
  inherits it only when the builder leaves it unset.

Absorbed alongside, as ordinary compile-time API changes: `ColorImage`'s
fields became private behind accessors, `size` became `resolution` on
`ColorImage`, `ImageData`, `TextureAtlas` and `TextureMeta`, and
`Visuals::code_bg_color` became `Visuals::code.bg_color`. harfrust 0.15 is an
API rewrite (`Font`, `ShaperFont`, `Buffer`, a fallible `harfrust::shape`);
`FontManager` was ported to it and the shaping golden tests pass with their
expected data unchanged.

Pixel verification: both offscreen harnesses pass under `FREMINAL_REQUIRE_GL=1`
in the `gl-pixel` dev shell with `xvfb-run` (the `freminal` `pixel_harness`
tests, and `freminal-windowing` with `gl-offscreen`). The manual smoke of the
scenarios the harnesses do not paint (overlays left idle, an OS theme switch,
a scale-factor change, multi-pane with a post-process shader) is still
outstanding: this lane could not open windows, so the maintainer runs it
before the bump merges.

### 0.36.2 → 0.37.0

Method: downloaded the 0.36.2 and 0.37.0 `egui`, `epaint`, `egui_glow` and
`egui-winit` crates from crates.io and `diff -u`'d every file named in the
table above. The `Upstream (0.36.2)` line references in the rows were not
re-measured; find the equivalent code by name.

| File | Diff | Assumptions discharged |
| --- | --- | --- |
| `egui_glow/src/painter.rs` | identical | A1, A2 |
| `epaint/src/textures.rs` | identical | A2 |
| `egui/src/data/output.rs` | `WidgetType` → `Role`; new `TextSelectionSettled` | A2 |
| `egui/src/layers.rs` | `ClippedShape::new`, after-rounding transforms; `drain` identical | A3 |
| `epaint/src/tessellator.rs` | `transform_after_tessellation`, color glyphs, `Shape::Band` | A4, A5 |
| `egui/src/context.rs` | `tessellate`, `graphics(_mut)`, `drain` call unchanged | A5, A7, A8, A10 |
| `epaint/src/texture_atlas.rs` | one arithmetic rewrite (`/ 2.0` → `* 0.5`) | A6 (upstream half) |
| `epaint/src/image.rs` | `std` → `alloc` path only | A6 (delta half) |
| `egui/src/ui.rs` | `Ui::id` → `scope_id`; `new` / `new_child` layer logic unchanged | A9 |
| `egui/src/hit_test.rs` | `visible` field on test helper; hidden-rule loop untouched | A11 |
| `egui-winit/src/lib.rs` | primary selection, activation token, accessibility | A13, A14 |
| `egui/src/data/input/raw_input.rs` | `append` keeps prior safe-area insets; `take` unchanged | A14 |

Outcome: **all live assumptions held unchanged** (A12 stays retired). Notes:

- **A4.** `ClippedShape` gained `transform_after_tessellation`; a callback's
  `rect` is now multiplied by it. freminal never sets it, so it is the
  identity and callbacks are emitted exactly as before, one primitive each, in
  order, with the `Primitive::Callback(_) => true` merge-break intact.
- **A6.** epaint 0.37 moved the font atlas behind a new
  `epaint/src/text/glyph_atlas.rs`. Its `clear()` rebuilds the
  `TextureAtlas` via `TextureAtlas::new`, which starts with
  `dirty = Rectu::EVERYTHING`, so a reset still produces a whole-image delta.
  `allocate` is unchanged (forward-only cursor).
- **A5–A7 consumers.** The cached-chrome atlas self-heal (`atlas_grew`) and
  `chrome_repaint_settled` named in A5, A6, A7 and A10 no longer exist in the
  tree (removed with the chrome cache in 124.5). The head/band/tail split now
  lives in `freminal-windowing/src/frame_paint.rs` and tessellates every slice
  fresh each frame, so stale UVs cannot arise. The upstream behaviours were
  still verified; the rows' `Our code` sites are stale and should be pruned
  separately.
- **A15.** egui-winit's `[features] default` set is unchanged, so the explicit
  list stands. Its `wayland` feature now also enables
  `arboard?/wayland-data-control`. Through feature unification this also moves
  freminal's own direct `arboard` reads (menu paste, `PasteUnsafe`) on Wayland
  onto the data-control protocol, falling back to X11 if the compositor lacks
  it. It also adds `wl-clipboard-rs` and the `hashbrown` 0.15 / `foldhash` 0.1
  duplicates. `ttf-parser` is still absent. `epaint` 0.37 still declares
  `harfrust` 0.12 and `skrifa` 0.44, so the `<0.13` hold stands. `glow` stays
  at 0.17 (`egui_glow` 0.37.0 still declares `glow = "0.17.0"`), and
  `winit` 0.30.13, `glutin` 0.32.3, `glutin-winit` 0.5.0 and
  `raw-window-handle` 0.6.2 are all unchanged in egui's own manifests.

Absorbed alongside, as ordinary compile-time API changes rather than silent
behaviour:

- `Id::new` is deprecated in favour of `Id::unique` (same hash, so persisted
  ids are unchanged) and `Ui::id` in favour of `Ui::scope_id` (same value).
  All call sites were migrated.
- `default_fonts` no longer includes the NotoEmoji and emoji-icon-font
  fallbacks; they moved to a new `monochrome_emoji_fonts` feature. freminal's
  chrome font stack starts from `FontDefinitions::default()`, so the workspace
  enables `monochrome_emoji_fonts` to keep the 0.36 chrome fallback chain.
- `OutputCommand::TextSelectionSettled` is new. egui-winit wrote it to the
  X11/Wayland PRIMARY selection, so a text selection in egui chrome (for
  example a settings text field) landed in PRIMARY, as in other X11 apps.
  With egui-winit's `clipboard` feature off (see A15),
  `freminal-windowing` takes it out of `PlatformOutput::commands` and writes
  PRIMARY itself.
- egui-winit's `create_window` now consumes `XDG_ACTIVATION_TOKEN` /
  `DESKTOP_STARTUP_ID`. freminal builds its own `WindowAttributes` in
  `freminal-windowing/src/event_loop.rs`, so this does not reach us.

### 0.36.1 → 0.36.2

Method: `cargo update` fetched the 0.36.2 `egui`, `epaint`, `egui_glow` and
`egui-winit` crates into `~/.cargo/registry/src/*/` alongside the 0.36.1
copies; every file named in the table above was `diff -u`'d between the two.
Most of the release is a mechanical `std::` → `core::` path rewrite, which
changes no behaviour.

| File | Diff | Assumptions discharged |
| --- | --- | --- |
| `egui/src/layers.rs` | `std` → `core` paths only | A3 |
| `epaint/src/texture_atlas.rs` | `std` → `core` paths only | A6 (upstream half) |
| `epaint/src/image.rs` | `std` → `core` paths only | A6 (delta half) |
| `egui/src/ui.rs` | `std` → `core` paths only | A9 |
| `epaint/src/tessellator.rs` | rect fast path now requires `angle == 0.0` | A4, A5 |
| `egui/src/hit_test.rs` | NaN-rect hardening; hidden-rule loop untouched | A11 |
| `egui_glow/src/painter.rs` | `std` → `core` paths only | A1, A2 |
| `egui/src/context.rs` | paths, plus a NaN widget-rect `debug_assert!` | A5, A7, A8, A10 |
| `epaint/src/textures.rs` | `std` → `core` paths only | A2 |
| `egui/src/data/output.rs` | `std` → `core` paths only | A2 |
| `egui-winit/src/lib.rs` | window creation split; Windows fullscreen shadow | A13 |

Outcome: **all twelve live assumptions held unchanged** (A12 stays retired).
None of the non-path changes touch a load-bearing behaviour:

- The tessellator change only affects rotated rects (it stops the
  axis-aligned fast path from dropping the rotation); callback handling and
  UV normalization are untouched.
- `hit_test.rs` now drops widgets whose `rect` (not just `interact_rect`) is
  NaN and looks up click/drag indices by id. The cross-layer hidden rule A11
  rests on is unchanged.
- `context.rs` gains `debug_assert!(!w.rect.any_nan())` when a widget is
  registered. This is a new debug-build panic for NaN widget rects, but no
  assumption depends on it.
- `egui-winit` factors `create_window` into a new public
  `apply_monitor_to_window_attributes` and suppresses the undecorated drop
  shadow in fullscreen on Windows. freminal builds its own
  `WindowAttributes` in `freminal-windowing/src/event_loop.rs` and never
  calls egui-winit's window creation, so neither change reaches us.
  `pixels_per_point` (A13) is unchanged.

`glow` stays at 0.17: `egui_glow` 0.36.2 still declares `glow = "^0.17.0"`.

### 0.35.0 → 0.36.1

Method: extracted the 0.36.1 `egui`, `epaint`, `egui_glow` and `egui-winit`
crates and `diff -u`'d every file named in the table above against the 0.35.0
copies in `~/.cargo/registry/src/*/`.

| File | Diff | Assumptions discharged |
| --- | --- | --- |
| `egui/src/layers.rs` | identical | A3 |
| `epaint/src/texture_atlas.rs` | identical | A6 (upstream half) |
| `epaint/src/image.rs` | identical | A6 (delta half) |
| `egui/src/ui.rs` | identical | A9 |
| `epaint/src/tessellator.rs` | cosmetic only (`fast_midpoint`, an import) | A4, A5 |
| `egui/src/hit_test.rs` | one `expect` attribute removed | A11 |
| `egui_glow/src/painter.rs` | `paint_and_update_textures` only | A1 holds, **A2 changed** |
| `egui/src/context.rs` | `run_logic`, `sync_window_theme`, hit-test filter | A5, A7, A8, A10 |
| `epaint/src/textures.rs` | `TexturesDelta` reshaped | **A2 changed** |
| `egui-winit/src/lib.rs` | modifiers, dropped files, IME purpose | A12 (now retired, see its entry), A13 |

Outcome: **A2 changed** (see its entry — the `TexturesDelta` reshape and drop
bomb, upstream #8356); **A6 held upstream but its consumer needed rewriting**
for the new per-texture delta vector. All eleven others held unchanged.

Absorbed alongside, all of them ordinary compile-time API changes rather than
silent behaviour (so not assumption rows):

- `RawInput::modifiers` was removed in favour of `egui::Event::ModifiersChanged`
  (#8336), and `egui_winit::State`'s replacement copy is **private with no
  accessor**. `Context::input(|i| i.modifiers)` is not a substitute: it only
  advances when a pass runs, so the pre-egui interception paths in
  `event_loop.rs` (the paste-shortcut interception and the Task 114 blocked-key
  routing) would read the _previous frame's_ modifiers and miss a `Ctrl` pressed
  in the same frame interval as the `V` that follows it. Hence
  `freminal-windowing/src/modifier_tracker.rs`, which mirrors the state from the
  same winit events, applying the same platform `command` rule and the same
  focus-loss reset.
- `RawInput::dropped_files` became `Vec<Arc<dyn DroppedFile>>`, whose `path()`
  returns `&Path` rather than the old `Option<PathBuf>` field. Behaviour is
  unchanged on native, where the `Option` was always `Some`.
- `Options::sync_window_theme` is new and **defaults to `true`**. It is a no-op
  for freminal: it emits `ViewportCommand::SetTheme` derived from egui's own
  `Options::theme_preference`, which freminal never sets (it manages themes
  entirely through its own palette system), and
  `event_loop.rs::process_viewport_command` does not handle `SetTheme` — the
  command falls into the catch-all and is logged at `trace`. If we ever _want_
  the OS titlebar to follow freminal's theme, this option plus a `SetTheme` arm
  is the route.

Pixel verification: see the "Symptom if broken" scenarios; `cargo test --all`,
`cargo clippy --all-targets --all-features -D warnings`, `cargo machete` and
`cargo xtask check-windows` all green.
