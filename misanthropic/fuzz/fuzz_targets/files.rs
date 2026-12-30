//! The commands of the memory tool and the text editor, one a line, run on
//! real directories: they touch nothing outside their own.
//!
//! Landlock keeps the thread that runs them to a temporary directory. So a
//! command that gets out does no harm, and shows: it is refused by the kernel,
//! not by the tool.
#![no_main]
use landlock::{
    ABI, Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetStatus,
};
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::tool::{
    Tool, Use, memory::FsMemoryBackend, text_editor::FsEditorBackend,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
};

/// In a command: the absolute path of the directory around the two tools'.
const OUTSIDE: &str = "@OUTSIDE@";
/// What the kernel says to a command that gets out.
const REFUSED: &str = "os error 13";

type Worker = (Sender<String>, Receiver<Result<(), String>>);

static WORKER: LazyLock<Mutex<Worker>> = LazyLock::new(|| {
    let (inputs, todo) = channel::<String>();
    let (done, results) = channel();
    std::thread::spawn(move || {
        let temporary = tempfile::tempdir().expect("a temporary directory");
        confine(temporary.path());
        // Deep enough that a few `..` stay in the temporary directory
        let outside = temporary.path().join("a/b/c");
        // Its threads are this one's children, and as confined
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .expect("a runtime");
        for input in todo {
            let result = runtime.block_on(run(&outside, &input));
            if done.send(result).is_err() {
                return;
            }
        }
    });
    Mutex::new((inputs, results))
});

/// Keep this thread, and those it starts, to `root`.
fn confine(root: &Path) {
    let all = AccessFs::from_all(ABI::V3);
    let root = PathFd::new(root).expect("it is there");
    let status = Ruleset::default()
        .handle_access(all)
        .and_then(|rules| rules.create())
        .and_then(|rules| rules.add_rule(PathBeneath::new(root, all)))
        .and_then(|rules| rules.restrict_self())
        .expect("Landlock");
    assert_eq!(
        status.ruleset,
        RulesetStatus::FullyEnforced,
        "this kernel can't confine the target, so it is not run"
    );
}

/// Every path under `dir`, but for what is in the two tools' own.
fn around(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).expect("readable") {
        let path = entry.expect("readable").path();
        if path.is_dir() && !path.ends_with("memory") && !path.ends_with("work")
        {
            paths.extend(around(&path));
        }
        paths.push(path);
    }
    paths.sort();
    paths
}

async fn run(outside: &Path, input: &str) -> Result<(), String> {
    let top = outside.ancestors().nth(3).expect("three deep");
    if outside.exists() {
        std::fs::remove_dir_all(top.join("a")).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(outside).map_err(|e| e.to_string())?;
    let canary = outside.join("canary.md");
    std::fs::write(&canary, "canary").map_err(|e| e.to_string())?;

    let memory = FsMemoryBackend::new(outside.join("memory")).await;
    let editor = FsEditorBackend::new(outside.join("work")).await;
    let mut memory = memory.map_err(|e| e.to_string())?;
    let mut editor = editor.map_err(|e| e.to_string())?.with_max_characters(99);
    let before = around(top);

    let there = outside.to_str().ok_or("not a text")?;
    for line in input.replace(OUTSIDE, there).lines().take(32) {
        let Ok(command) = serde_json::from_str::<serde_json::Value>(line)
        else {
            continue;
        };
        let results = [
            memory.call(Use::new("memory", command.clone())).await,
            editor
                .call(Use::new("str_replace_based_edit_tool", command))
                .await,
        ];
        for result in results {
            let said = format!("{result:?}");
            if said.contains(REFUSED) || said.contains("canary\\n") {
                return Err(format!("{line} got out: {said}"));
            }
        }
        let left = std::fs::read_to_string(&canary).ok();
        if around(top) != before || left.as_deref() != Some("canary") {
            return Err(format!("{line} changed what is outside"));
        }
    }
    Ok(())
}

fuzz_target!(|input: &str| {
    // Or it could be the model that says so
    if input.contains(REFUSED) || input.contains("canary") {
        return;
    }
    let worker = WORKER.lock().expect("a crash ends the process");
    let (inputs, results) = &*worker;
    inputs.send(input.to_owned()).expect("the worker runs");
    if let Err(error) = results.recv().expect("the worker did not panic") {
        panic!("{error}");
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 0)
});
