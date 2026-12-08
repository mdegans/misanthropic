# Web Chat Demo

The web chat demo is a simple chat example featuring streaming, tool use, and persistent state. It is built using Dioxus and Tailwind CSS for the frontend, and Shuttle for the backend.

## Contents

Both the frontend and backend must be running for the app to work. Startup order does not matter.

- [Frontend](frontend/README.md)
- [Backend](backend/README.md)

## Looking at the UI from a headless box

`scripts/ui_check.py` drives the frontend in a headless browser and saves
screenshots: standard-library Python speaking plain WebDriver HTTP to
`chromedriver`. Unpack the `linux64` `chrome-headless-shell` and
`chromedriver` zips of one [Chrome for Testing] version under
`~/.local/opt/chrome-for-testing/<version>/` (no root needed), serve the
frontend, then run steps in order:

```sh
python3 -I chat/scripts/ui_check.py http://127.0.0.1:8080/chat/ \
    --wait-css textarea.input-box \
    --type textarea.input-box "Hello" --enter textarea.input-box \
    --wait-text "Hello" --screenshot /tmp/chat.png
```

A wait that times out exits 1, naming the step, and saves what the page
showed as `<screenshot>.timeout.png`. Where unprivileged user namespaces are
blocked (Ubuntu 23.10+), Chrome's sandbox can't start: pass `--no-sandbox`.
`just chat-ui-check <url> <steps…>` runs the same script.

[Chrome for Testing]: https://googlechromelabs.github.io/chrome-for-testing/
