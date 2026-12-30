//! What a model sends as the input of a tool this crate has types for: the
//! typed command says the same as the JSON, and a call can be made from it.
#![no_main]
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::tool::{Use, bash, browser, computer, memory, text_editor};
use misanthropic_fuzz::round_trip;

fuzz_target!(|json: &str| {
    // As a call has it: with one value for each name
    let Ok(input) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };
    let json = &input.to_string();
    round_trip::<bash::Command>(json);
    round_trip::<bash::Reply>(json);
    round_trip::<bash::Chunk>(json);
    round_trip::<memory::Command>(json);
    round_trip::<text_editor::Command>(json);
    if let Some(command) = round_trip::<computer::Command>(json) {
        let call = Use::from(command.clone());
        let again = computer::Command::try_from(&call);
        assert_eq!(again.ok(), Some(command), "by way of {call:?}");
    }
    if let Some(command) = round_trip::<browser::Command>(json) {
        let call = Use::from(command.clone());
        let again = browser::Command::try_from(&call);
        assert_eq!(again.ok(), Some(command), "by way of {call:?}");
    }
    // The call itself, whatever it says it is for
    if let Some(call) = round_trip::<Use>(json) {
        for name in [None, Some("computer"), Some("browser")] {
            let mut call = call.clone();
            if let Some(name) = name {
                call.toolset_name = Some(name.into());
            }
            let _ =
                computer::Command::try_from(&call).map_err(|e| e.to_string());
            let _ =
                browser::Command::try_from(&call).map_err(|e| e.to_string());
        }
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
