//! Media query lists for `matchMedia` (GAPS B647): parsed, evaluated and serialized as `@media` does it.

use mrt_style::cssom::{media_matches, media_text};
use mrt_style::set_screen_size;
use style::queries::values::PrefersColorScheme::{Dark, Light};

#[test]
fn a_query_matches_as_in_css() {
    // (the one test of this process that depends on the screen)
    set_screen_size(1600, 900);
    for (query, matches) in [
        ("", true), (" ", true), ("all", true), ("print", false), ("SCREEN", true), ("tv", false),
        // `not` is for the whole query
        ("not all and (prefers-color-scheme: dark)", true), ("not all", false), ("not screen and (max-width: 1px)", true),
        ("not (min-width: 1px)", false), ("(max-width: 1px) or (min-width: 1px)", true), ("(min-width: 1px) and (not (max-width: 1px))", true),
        ("print, (width: 800px)", true), ("(width >= 800px)", true), ("(400px < width < 800px)", false), ("(min-width: calc(40em + 1px))", true),
        ("(min-width: 51em)", false), ("(aspect-ratio: 4/3)", true), ("(orientation: landscape)", true),
        // what does not parse, or is not known, matches nothing, also after `not`
        ("(min-width: )", false), ("not (foo)", false), ("(foo), all", true), ("and", false),
        // the screen, not the window
        ("(device-width: 1600px) and (device-height: 900px)", true), ("(device-aspect-ratio: 16/9)", true), ("(-moz-device-orientation: landscape)", true),
        // a desktop without preferences
        ("(prefers-reduced-motion: no-preference)", true), ("(prefers-reduced-motion)", false), ("(prefers-contrast)", false),
        ("(forced-colors: none)", true), ("(color)", true), ("(color: 8)", true), ("(monochrome)", false), ("(color-index: 0)", true),
        ("(color-gamut: srgb)", true), ("(color-gamut: p3)", false), ("(grid: 0)", true), ("(update: fast)", true), ("(overflow-block: scroll)", true),
        ("(overflow-inline)", true), ("(dynamic-range: standard)", true), ("(video-dynamic-range: high)", false), ("(display-mode: browser)", true),
        ("(display-mode: standalone)", false), ("(-webkit-transform-3d)", true), ("(hover: hover) and (pointer: fine)", true), ("(scripting: enabled)", true),
        // not known to release Firefox
        ("(inverted-colors: none)", false), ("(prefers-reduced-transparency: no-preference)", false), ("(display-mode: picture-in-picture)", false),
    ] {
        assert_eq!(media_matches(query, (800.0, 600.0), Light), matches, "{query}");
    }
    assert!(media_matches("(prefers-color-scheme: dark)", (800.0, 600.0), Dark));
    assert!(!media_matches("not all and (prefers-color-scheme: dark)", (800.0, 600.0), Dark));
    assert!(media_matches("(width: 0)", (0.0, 0.0), Light));
}

#[test]
fn a_query_serializes_as_in_css() {
    for (query, text) in [
        ("", ""), ("ALL", "all"), ("(MIN-WIDTH:1PX)", "(min-width: 1px)"), ("not  all  and (color)", "not all and (color)"),
        ("all and (color), print", "(color), print"), ("(min-width: )", "(min-width: )"), ("and", "not all"), ("screen,,print", "screen, not all, print"),
    ] {
        assert_eq!(media_text(query), text, "{query}");
        assert_eq!(media_text(text), text, "{text} again");
    }
}
