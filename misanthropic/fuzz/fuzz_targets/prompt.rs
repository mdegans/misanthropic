//! A saved prompt, and replies on the lines after it: it is the same when it is
//! saved and read again, and what the caching methods build is what
//! `check_cache` allows.
#![no_main]
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt, openai::ChatCompletionRequest, prompt::Message, response,
};
use misanthropic_fuzz::{round_trip, saved, seat};

fn cache(prompt: &Prompt) {
    let ok = |prompt: &Prompt, by: &str| {
        let checked = prompt.check_cache();
        assert!(checked.is_ok(), "{by}: {checked:?}");
        saved(prompt);
    };
    // Those that can refuse, for any prompt
    let refusing = [
        ("cache_1h", prompt.clone().cache_1h()),
        ("auto_cache", prompt.clone().auto_cache()),
        ("auto_cache_1h", prompt.clone().auto_cache_1h()),
    ];
    for (by, cached) in refusing {
        if let Ok(cached) = cached {
            ok(&cached, by);
            if let Ok(warm) = cached.prewarm() {
                ok(&warm, "prewarm");
            }
        }
    }
    for n in [0, 1, 2, 5, usize::MAX] {
        let mut windowed = prompt.clone();
        match windowed.cache_windowed_1h(n) {
            Ok(()) => ok(&windowed, "cache_windowed_1h"),
            Err(_) => assert_eq!(&windowed, prompt, "changed on an error"),
        }
    }
    // Those that can't, for one that is right to begin with
    if prompt.check_cache().is_ok() {
        ok(&prompt.clone().cache(), "cache");
        for n in [0, 1, 2, 5, usize::MAX] {
            let mut windowed = prompt.clone();
            windowed.cache_windowed(n);
            ok(&windowed, "cache_windowed");
        }
        if let Ok(warm) = prompt.prewarm() {
            ok(&warm, "prewarm");
        }
    }
}

fuzz_target!(|text: &str| {
    let mut lines = text.lines();
    let Some(mut prompt) = lines.next().and_then(round_trip::<Prompt>) else {
        return;
    };
    let _ = (prompt.has_unknown(), prompt.unfinished_server_tool_uses());
    cache(&prompt);

    for line in lines.take(4) {
        if let Ok(reply) = serde_json::from_str::<response::Message>(line) {
            seat(&mut prompt, reply);
        } else if let Ok(message) = serde_json::from_str::<Message>(line) {
            seat(&mut prompt, message);
        }
    }
    cache(&prompt);
    round_trip::<ChatCompletionRequest>(
        &serde_json::to_string(&ChatCompletionRequest::from(&prompt))
            .expect("serializes"),
    )
    .expect("reads back");
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
