//! docs.rs shows what `[package.metadata.docs.rs]` turns on, and a feature that
//! is not in it is one nobody finds.

use std::{collections::BTreeSet, process::Command};

use serde_json::Value;

/// For this crate's own tests, with nothing public.
const INTERNAL: [&str; 2] = ["__skills", "blallama"];

#[test]
fn docs_rs_shows_every_feature() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--offline", "--format-version=1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "misanthropic")
        .unwrap();

    let shown: BTreeSet<&str> = package["metadata"]["docs"]["rs"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature.as_str().unwrap())
        .collect();
    let public: BTreeSet<&str> = package["features"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|feature| *feature != "default" && !INTERNAL.contains(feature))
        .collect();
    assert_eq!(shown, public);
}
