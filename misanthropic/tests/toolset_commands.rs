//! Every command of the client toolsets can be built from outside the crate,
//! where their variants are `#[non_exhaustive]`, for an example or a test.
#![cfg(all(feature = "computer", feature = "browser"))]

use misanthropic::tool::{ScrollDirection, Use, browser, computer};

/// The members that `calls` are to, sorted.
fn names(calls: impl IntoIterator<Item = Use>) -> Vec<String> {
    let mut names: Vec<_> =
        calls.into_iter().map(|call| call.name.into()).collect();
    names.sort_unstable();
    names
}

#[test]
fn every_computer_command_can_be_built() {
    use computer::{Click, Command, Known};

    let click = || Click::at([1, 2]).holding("shift");
    let commands = [
        Known::Screenshot,
        Known::zoom([0, 0, 9, 9]),
        Known::LeftClick(click()),
        Known::RightClick(click()),
        Known::MiddleClick(click()),
        Known::DoubleClick(click()),
        Known::TripleClick(Click::default()),
        Known::left_click_drag([1, 2], [3, 4]),
        Known::mouse_move([1, 2]),
        Known::LeftMouseDown,
        Known::LeftMouseUp,
        Known::CursorPosition,
        Known::scroll(ScrollDirection::Down, 3, None),
        Known::type_text("hello"),
        Known::key("Return", Some(2)),
        Known::hold_key("shift", 0.5),
        Known::wait(1.0),
    ];
    let calls = commands.map(Use::from);
    for call in &calls {
        let back = Command::try_from(call).unwrap();
        assert!(matches!(back, Command::Known(_)), "{back:?}");
    }
    assert_eq!(names(calls), computer::MEMBERS);
}

#[test]
fn every_browser_command_can_be_built() {
    use browser::{Click, Command, Element, Filter, Known, Point};

    let (point, element) = (Point::new(1, 2), || Element::new("ref_2"));
    let click = || Click::new(element()).holding("ctrl");
    let commands = [
        Known::navigate("https://example.com"),
        Known::screenshot(),
        Known::zoom([0, 0, 9, 9]),
        Known::LeftClick(click()),
        Known::RightClick(click()),
        Known::MiddleClick(click()),
        Known::DoubleClick(click()),
        Known::TripleClick(Click::new(point)),
        Known::hover(point),
        Known::left_click_drag(point, Point::new(3, 4)),
        Known::left_mouse_down(point),
        Known::left_mouse_up(point),
        Known::mouse_move(point),
        Known::scroll(point, ScrollDirection::Up, None),
        Known::scroll_to(element()),
        Known::type_text("hello"),
        Known::key("Enter", None),
        Known::hold_key("shift", 0.5),
        Known::wait(1.0),
        Known::read_page(Some(Filter::All), None, Some(element())),
        Known::find("the search box"),
        Known::get_page_text(),
        Known::form_input(element(), true),
        Known::file_upload(element(), Some(vec!["a.txt".into()]), None),
        Known::read_console(),
        Known::read_network(),
        Known::javascript_exec("1 + 1"),
        Known::NewTab,
        Known::ListTabs,
        Known::switch_tab("tab-1"),
        Known::close_tab("tab-1"),
    ];
    for command in commands.clone() {
        let has_tab = !matches!(command, Known::NewTab | Known::ListTabs);
        let call = Use::from(command.in_tab("tab-2"));
        let Command::Known(back) = Command::try_from(&call).unwrap() else {
            panic!("not known: {call:?}");
        };
        assert_eq!(back.tab_id(), has_tab.then_some("tab-2"), "{back:?}");
    }
    assert_eq!(names(commands.map(Use::from)), browser::MEMBERS);
}
