# stylo 0.22.0, vendored for the mini runtime

This is the `stylo` crate 0.22.0 from crates.io, the style engine Firefox syncs, with a few changes.
`mrt-style`, `mrt-layout` and `mrt-js` use it through `[patch.crates-io]`.

Why: the runtime builds Stylo in its Servo configuration. In that configuration, a property marked
`engine = "gecko"` gets no parser and no computed value, so the runtime dropped every declaration of
it: in style sheets, in `style` attributes and in `element.style`. 116 of release Firefox's 464
hyphenated property names were refused that way. Instagram reveals its app by removing
`content-visibility: hidden` from the root, so its page stayed blank (tab-hibernation session 75).

The code for those properties is already in this crate; only the generator leaves it out. So the
changes switch Gecko's own code on, they do not reimplement it.

## Changes

| File | Change |
|---|---|
| `properties/longhands.toml`, `properties/shorthands.toml` | `engine = "gecko"` removed from 88 properties: the 67 Gecko-only properties found on the nine replayed sites, the rest of their logical groups, the longhands of their shorthands, and four more shorthands whose longhands were then all there (`scroll-margin-block`, `scroll-margin-inline`, `page-break-before`, `contain-intrinsic-size`). The list is in tab-hibernation's DESIGN, "Gecko-only properties in the Servo build". 33 of Firefox's names are still refused (GAPS B76) |
| `properties/longhands.toml` | `view-transition-name` and `view-transition-class` have `servo_restyle_damage = "repaint"` (tab-hibernation task 8facd). Unannotated, they got the default `rebuild_box` (relayout): Google Images sets `view-transition-name: none` on the root and takes it off around each preview click, so the runtime reframed the whole document twice per click. Gecko's `nsStyleUIReset::CalcDifference` gives these properties `nsChangeHint_RepaintFrame` or `nsChangeHint_NeutralChange` |
| `properties/helpers/animated_properties.mako.rs` | `ContentVisibility`'s `Animate`, `ComputeSquaredDistance` and `ToAnimatedZero` (Gecko's own) no longer gated to the gecko feature |
| `properties/shorthands.rs` | `column_rule`, `text_wrap`, `_webkit_text_stroke`, `font_synthesis` and `text_emphasis` no longer gated to the gecko feature |
| `values/specified/font.rs` | `FontSynthesisStyle` derives `Serialize` and `Deserialize`, as the Servo configuration needs for a computed value |
| `properties/properties.mako.rs` | The Servo size of `ComputedValues` is 240 bytes, not 232: the `XUL` style struct (`-moz-box-*`, which `-webkit-box-*` alias) is now generated |
| `stylesheets/supports_rule.rs` | `font-format()` and `font-tech()` in `@supports` and `CSS.supports` answer as Gecko's `gfxPlatform::IsFontFormatSupported` with release 157's prefs, not `false` (mrt-style also sets `layout.css.font-tech.enabled`, which Gecko's build always has on) |
| `stylesheets/rule_parser.rs` | `@container` rules are parsed in the Servo build too (tab-hibernation session 107: CNN inserts 28 with `insertRule`, which threw SyntaxError). `container-type` stays off (`layout.container-queries.enabled`, GAPS B76), so no element is a query container and no `@container` rule matches, as in Firefox on a page with no containers |
| `matching.rs` | `finish_restyle` calls `process_animations` in the Servo build again (tab-hibernation B81, ca52c; session 77 had removed the call, GAPS D92): the runtime now keeps one animation set per document across style builds and moves its timeline at each refresh tick (`mrt-style/src/animations.rs`). A finished CSS animation that fills forwards (`forwards`, `both`) is kept in the set, as Gecko keeps its last keyframe; Servo dropped every finished one |
| `servo/animation.rs` | `Animation::update_from_other`: a new `animation-delay` counts from the start of the first iteration (Servo's `started_at` had moved on by each iteration done, so a seek by a more negative delay missed them; WPT `Event-dispatch-on-disabled-elements.html`), and an infinite animation's iteration count is counted again too. `Animation::properties_changed` is public, for `commitStyles` (task ca52c) |
| `values/specified/ui.rs` | `PointerEvents`'s SVG keywords (`visiblePainted`, `visibleFill`, `visibleStroke`, `visible`, `painted`, `fill`, `stroke`, `all`) no longer gated to the gecko feature (tab-hibernation task 8d43b): the Servo build dropped `pointer-events: all`, which X's new-posts pill sets inside a `pointer-events: none` wrapper, so the bridge tab's copy let clicks through to the post below. Hit testing reads only `!= none`, as Gecko does for HTML. Eight more enums still gate keywords to gecko (GAPS B76) |
| `servo/media_features.rs` | Gecko's `scripting` media feature, always `enabled`: the runtime styles documents whose scripts run, and html.css hides `<noscript>` with `@media (scripting)` (tab-hibernation task 3843: X's `<noscript>` text was laid out above its app). Its atom is added to `vendor/stylo_atoms/static_atoms.txt` (`stylo_atoms` 0.22.0, vendored for that one line and patched in like `stylo`) |
| `servo/selector_parser.rs` | `::first-line` (and the legacy `:first-line`) parses: a lazy `PseudoElement::FirstLine` (tab-hibernation task 93100, GAPS B278). The Servo build refused it, so `querySelector('#x::first-line')` threw `SyntaxError` and a sheet's rule list naming it was dropped whole; Firefox parses both. Layout never asks for its style, so it styles nothing, and the selector APIs match no element with it, as DOM says |
| `selector_parser.rs`, `servo/selector_parser.rs`, `stylesheets/{rule_parser,scope_rule,supports_rule}.rs` | `SelectorParser` has a `for_dom_apis` field, true only in `parse_author_origin_no_namespace` (`querySelector`, `matches`, `closest`); the Servo `parse_has` takes `:has()` when it is set, with `layout.css.has-selector.enabled` still off (task 93100). Those APIs match directly and need no invalidation; style rules keep `:has()` off until restyle invalidates it (GAPS B76) |
| `servo/selector_parser.rs` | `ServoElementSnapshot`'s attribute reads (`get_attr`, `any_attr_ignore_ns`) find nothing in a snapshot that stored no attributes, as Gecko's snapshot without `Flags::Attributes`, instead of unwrapping `None` (tab-hibernation task dee0e). `StylesheetInvalidationSet` reads a snapshot's old class and id without checking `has_attrs()`, so a page sheet added after an element's state changed (Wikipedia's portal) panicked the layout thread |
| `servo/selector_parser.rs` | `ServoElementSnapshot` keeps the element's custom states from before a change (`custom_states`), so `:state()` rules are invalidated as with Gecko's `mCustomStates` (tab-hibernation task 74e5d, GAPS B464). The Servo build had a stub |
| `servo/shadow_parts.rs`, `servo/mod.rs`, `servo/selector_parser.rs` | `ShadowParts` is public, for mrt-style. It splits at HTML's white space, and `imported_part` gives the last part exported under a name, both as Gecko's `ShadowParts.cpp`. `ServoElementSnapshot::imported_part` reads the old `exportparts`; the Servo build had a stub (tab-hibernation task 79791, GAPS B476) |
| `values/specified/box.rs`, `style_adjuster.rs` | `display: -webkit-box` and `-webkit-inline-box` (and the `FlowRoot` constant) parse in the Servo build too, and `adjust_for_webkit_line_clamp` runs there (tab-hibernation task 1e33a): a `-webkit-box` with `-webkit-line-clamp` and `-webkit-box-orient: vertical` computes to `flow-root` (or `inline-block`), as in Gecko. Yahoo's story headlines (`display:-webkit-box; -webkit-box-orient:vertical; -webkit-line-clamp:3`) had their `display` dropped, so they were not clamped. mrt-layout builds the clamp and the legacy box (a flex container emulating it) |
| `values/specified/font.rs` | `FontSize::quantize_font_size` snaps to whole app units (1/60 px), as Firefox 162's does (bugs 2082794 and before; tab-hibernation task 12c1f): `0.8em` was 12.7969px, not 12.8px |
| `device/servo.rs` | `system_color` gives Firefox 162's colors for web content, light and dark, as headless Firefox computes them (tab-hibernation task cf461, GAPS B490): `ButtonFace` is #e9e9ed, not Servo's #dcdcdc |
| `values/specified/color.rs`, `device/servo.rs` | The system colors of Gecko's own that `forms.css` gives controls: `-moz-Combobox`, `-moz-ComboboxText`, `-moz-DisabledField` and `-moz-ButtonDisabledFace`. As in Gecko, only the combobox's two parse in a page's sheets (tab-hibernation task ec50932e, GAPS B535). The Servo build dropped the declarations. Those for a button under the mouse or pressed (`-moz-ButtonHover*`, `-moz-ButtonActive*`) are still unknown: no element matches `:hover` or `:active` here (B302) |
| `device/servo.rs` | `set_default_color_scheme`: the scheme of what has `color-scheme: normal`, which `<meta name=color-scheme>` sets, as Gecko's `Document::DefaultColorScheme` (tab-hibernation task 1b26fccc, GAPS B524). Servo used the preferred scheme there |
| `servo/selector_parser.rs` | The pseudo-elements a page may name are Firefox's (tab-hibernation task 8f289, GAPS B502): `::-moz-range-track`, `::-moz-range-progress`, `::-moz-range-thumb`, `::-moz-meter-bar`, `::cue` and `::target-text` are new, `::color-swatch` is called `::-moz-color-swatch`, and `::slider-*` parse only in the browser's own sheets, as with release prefs. Those of controls take `:hover` and the like after them. `PseudoElement::parse_for_computed_style` parses `getComputedStyle`'s argument as Gecko's `parse_ignore_enabled_state`. Not here: those with an argument (`::highlight()`, `::view-transition-group()`) and unknown `::-webkit-` ones |
| `servo/selector_parser.rs` | `:lang()` takes a list of ranges and is allowed after `::part()`, as in Gecko's parser (tab-hibernation task 5422cd9f, GAPS B533). mrt-style matches the ranges |
| `values/specified/box.rs` | `AlignmentBaseline::MozMiddleWithBaseline` (`vertical-align: -moz-middle-with-baseline`) no longer gated to the gecko feature (tab-hibernation task 97dcb30b, GAPS B519): `align=middle` and `align=center` on an image map to it. mrt-layout's line layout had the code for it already |

To see every change: `diff -r ~/.cargo/registry/src/index.crates.io-*/stylo-0.22.0 vendor/stylo` (and `stylo_atoms-0.22.0` against `vendor/stylo_atoms`).

## Switching on another Gecko-only property

1. Remove its `engine = "gecko"` line, and those of the other properties in its logical group (the
   generator checks that a group is balanced).
2. Build `mrt-style`. Code gated with `#[cfg(feature = "gecko")]` that the property needs shows up as
   errors; un-gate it when it uses no Gecko bindings. A property whose code calls Gecko bindings
   needs that part translated.
3. If a new style struct appears, update the Servo `size_of_test!(ComputedValues, ...)`.
