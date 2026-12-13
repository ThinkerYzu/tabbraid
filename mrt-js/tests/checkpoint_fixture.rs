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

        assert!(page.eval(
            "const observer = new MutationObserver(() => {});",
            "fixture-observer"
        ));
        assert_eq!(page.checkpoint_fixture_census(), Err("observers".into()));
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
        page.enable_bridge();
        assert_eq!(
            page.checkpoint_fixture_census(),
            Err("bridge-enabled".into())
        );
    }
    mrt_js::shutdown();
    println!("checkpoint fixture eligibility checks passed");
}
