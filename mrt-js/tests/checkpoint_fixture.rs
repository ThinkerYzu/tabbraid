use mrt_js::mrt_style::mrt_dom::{DocumentParser, Dom};
use mrt_js::{GlobalOptions, Page};

fn fixture() -> Page {
    let mut page = Page::new(Dom::parse(
        "<!doctype html><button id='target'>Click</button>",
    ));
    assert!(page.eval(
        r#"
        const node = document.getElementById("target");
        const graph = { node };
        graph.alias = node;
        graph.self = graph;
        node.checkpoint = graph;
        const listener = (() => {
            let count = 0;
            return () => { graph.count = ++count; };
        })();
        node.addEventListener("click", listener);
        node.dispatchEvent(new Event("click"));
        if (graph.count !== 1 || graph.alias !== graph.node || graph.self !== graph) {
            throw new Error("fixture state");
        }
        "#,
        "checkpoint-fixture",
    ));
    page
}

fn main() {
    {
        let mut page = fixture();
        let census = page.checkpoint_fixture_census().expect("eligible fixture");
        assert!(census.contains("/ListenerList\t"), "{census}");
        assert!(census.contains("/Function\t"), "{census}");
        println!("eligible fixture:\n{census}");

        assert!(page.eval(
            "const timeout = setTimeout(() => {}, 60000);",
            "fixture-timer"
        ));
        assert_eq!(
            page.checkpoint_fixture_census(),
            Err("pending-tasks".into())
        );
        assert!(page.eval("clearTimeout(timeout);", "fixture-clear-timer"));
        assert!(page.checkpoint_fixture_census().is_ok());

        // An observer with nothing to deliver is admitted since task e39c6 (the checkpoint saves it);
        // one whose records wait for delivery is refused, but after a task that mutated its records
        // were delivered at the microtask checkpoint.
        assert!(page.eval(
            "const observer = new MutationObserver(() => {}); observer.observe(document.body, { attributes: true });",
            "fixture-observer"
        ));
        assert!(page.checkpoint_fixture_census().is_ok());
        assert!(page.eval("document.body.setAttribute('data-x', '1');", "fixture-mutation"));
        assert!(page.checkpoint_fixture_census().is_ok());
    }
    {
        let mut page = fixture();
        assert!(page.new_frame_global(&GlobalOptions::localhost()).is_some());
        assert_eq!(
            page.checkpoint_fixture_census(),
            Err("multiple-realms-or-worker".into())
        );
    }
    {
        let mut page = fixture();
        page.begin_parse(DocumentParser::new("<p>pending</p>"));
        assert_eq!(
            page.checkpoint_fixture_census(),
            Err("parser-active".into())
        );
        // (A page with the bridge is no longer refused as such since task c280b: checkpoint_restore
        // saves one.)
    }
    mrt_js::shutdown();
    println!("checkpoint fixture eligibility checks passed");
}
