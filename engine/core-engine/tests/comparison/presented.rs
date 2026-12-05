//! What a host is given of a carried property (LLP 1190 C4). A carried accessibility
//! state is a bit of the node's `Authored` row, so a write to it after the host
//! acknowledged the node is a revision the host applies.
use super::*;
use contract_difftest::script::Event as Input;
use exact_scene::{state, Authored, Side};

const SOURCE: &str = "component App\n  state busy = false\n  action flip\n    busy = not busy\n  action hold\n    busy = true\n  view\n    column\n      button \"Flip\" press=flip testId=\"flip\"\n      button \"Hold\" press=hold testId=\"hold\"\n      text \"label\" aria-busy=busy testId=\"row\"\n";

/// The state bits the host's applied scene holds for a node.
fn state_of<E: Engine>(host: &Host<E>, node: u32) -> u32 {
    let sides = host.scene.tables().sides;
    let row = Authored::of(&sides).get(&u64::from(node));
    row.map_or(0, |(row, _)| row.state)
}

/// A text bound to `aria-busy`, acknowledged while it is false: a turn that changes only
/// that cell gives the host a revision whose applied scene holds the state, a second
/// write of the value it holds gives it none, and the write back clears it.
#[test]
fn an_accessibility_state_written_after_the_acknowledgement_reaches_the_host() {
    let plan = contract::compile(SOURCE).unwrap();
    let plan = Plan::decode(&plan.encode()).unwrap();
    let (mut core, _) = hosts(&plan, false).unwrap();
    core.engine.open("/").unwrap();
    assert_eq!(core.receive(), Ok(Some(Verdict::Accepted)));
    let find = Question::Find {
        test_id: "row".into(),
    };
    let Ok(Answered::Node(Some(row))) = core.engine.sync(find) else {
        panic!("the row is shown");
    };
    let busy = exact_scene_schema::PropId::AccessibilityBusy as u16;
    assert_eq!(core.engine.carried(row), [(busy, "false".to_owned())]);
    assert_eq!(state_of(&core, row) & state::BUSY, 0);
    let mut head = core.scene.header.revision;
    for (press, held, published) in [
        ("flip", true, true),
        ("hold", true, false),
        ("flip", false, true),
        ("flip", true, true),
    ] {
        case_input(&mut core, &Input::Tap(press.into())).unwrap();
        assert_eq!(core.engine.carried(row), [(busy, held.to_string())]);
        let receipt = core.receive();
        let expected = published.then_some(Verdict::Accepted);
        assert_eq!(receipt, Ok(expected), "{press}: the host's revision");
        assert_eq!(core.scene.header.revision > head, published, "{press}");
        assert_eq!(state_of(&core, row) & state::BUSY != 0, held, "{press}");
        head = core.scene.header.revision;
    }
}

/// The state bits and the progress value the host's applied scene holds for a named node.
fn stated<E: Engine + Deadlines>(host: &mut Host<E>, name: &str) -> (u32, u32) {
    let find = Question::Find {
        test_id: name.into(),
    };
    let Ok(Answered::Node(Some(node))) = host.engine.sync(find) else {
        panic!("{name} is shown");
    };
    let sides = host.scene.tables().sides;
    let row = Authored::of(&sides).get(&u64::from(node));
    row.map_or((0, 0), |(row, _)| (row.state, row.value))
}

/// A busy progress bar half way: the reference's host, which is given what the current
/// engine's accessibility publisher publishes and nothing a reader in this harness
/// derives, holds the bar busy and valued at 500000 millionths, and so does the core's.
#[test]
fn a_progress_bar_is_valued_as_the_accessibility_publisher_gives_it() {
    let source = "component App\n  view\n    column\n      view role=\"progressbar\" aria-busy=true aria-valuenow=\"50\" testId=\"bar\"\n        text \"in\"\n";
    let plan = contract::compile(source).unwrap();
    let plan = Plan::decode(&plan.encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let (mut core, mut reference) = hosts(&plan, false).unwrap();
    core.engine.open("/").unwrap();
    reference.engine.open("/").unwrap();
    assert_eq!(core.receive(), Ok(Some(Verdict::Accepted)));
    assert_eq!(reference.receive(), Ok(Some(Verdict::Accepted)));
    let given = stated(&mut reference, "bar");
    assert_eq!(given, (state::BUSY | state::VALUED, 500_000), "reference");
    assert_eq!(stated(&mut core, "bar"), given, "core");
}

/// A heading is the one node on which the current engine's publisher writes a level: the
/// authored level, or 2 where none is authored. Both hosts are given the same row.
#[test]
fn a_heading_is_given_its_level_on_both_hosts() {
    use exact_scene::Heading;
    for (level, expected) in [(" aria-level=1", 1), ("", 2), (" aria-level=6", 6)] {
        let source = format!(
            "component App\n  view\n    column\n      text \"Heading\" role=\"heading\"{level} testId=\"h\"\n      text \"body\"\n"
        );
        let plan = contract::compile(&source).unwrap();
        let plan = Plan::decode(&plan.encode()).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{missing:?}");
        let (mut core, mut reference) = hosts(&plan, false).unwrap();
        core.engine.open("/").unwrap();
        reference.engine.open("/").unwrap();
        assert_eq!(core.receive(), Ok(Some(Verdict::Accepted)));
        assert_eq!(reference.receive(), Ok(Some(Verdict::Accepted)));
        fn given<E: Engine + Deadlines>(host: &mut Host<E>) -> Vec<u32> {
            let sides = host.scene.tables().sides;
            let rows = Heading::of(&sides);
            rows.values().map(|(row, _)| row.level).collect()
        }
        assert_eq!(given(&mut reference), [expected], "reference{level}");
        assert_eq!(given(&mut core), [expected], "core{level}");
    }
}
