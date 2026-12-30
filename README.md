# `misanthropic` project

The `misanthropic` project provides a simple, ergonomic client for the Anthropic Messages API along with some example applications. It is designed to be easy to use and integrate into your own projects.

## Contents:

- [the `misanthropic` crate itself](misanthropic/README.md)
- [the `chat` demo](chat/README.md)
- `bashd`: the daemon in the Docker image that the crate's bash tool runs
  commands in

Command line examples are in [`misanthropic/examples`](misanthropic/examples/README.md),
and skills for coding agents in [`.claude/skills`](.claude/skills/).

## Developing

This project uses [`just`](https://github.com/casey/just) as a task runner.
After cloning, enable the pre-commit gate once:

```sh
just install-hooks   # runs `just test` before every commit
```

- `just test` — the offline gate: format, lint, docs, and the tests with all
  features, the default ones and none (mirrors CI; costs nothing per commit).
- `just test-ignored` — the `#[ignore]`d tests that hit the live API (needs an
  API key in `misanthropic/api.key`).

Please do not bypass the gate with --no-verify.

## FAQ

See the [crate's README](misanthropic/README.md#faq).