#!/usr/bin/env python3
"""Drive the chat demo in a headless browser and save screenshots.

A small WebDriver client over plain HTTP (standard library only), for
looking at the web UI from a box with no desktop: it starts `chromedriver`
on a free port, opens a page in Chrome for Testing's `chrome-headless-shell`,
runs the steps given on the command line in order, and saves PNGs.

    python3 -I chat/scripts/ui_check.py http://127.0.0.1:8080/chat/ \\
        --wait-css textarea.input-box \\
        --type textarea.input-box "Hello" --enter textarea.input-box \\
        --wait-text "Hello" --screenshot /tmp/chat.png

`--print-text [SELECTOR]` prints what the page (or each element matching
SELECTOR) shows, so a conversation's replies can be read without a
screenshot. `--type-file SELECTOR PATH` types a file, its line breaks as
Shift+Enter, so a message of several paragraphs goes as one:

    python3 -I chat/scripts/ui_check.py http://127.0.0.1:8080/chat/ \\
        --type-file textarea.input-box message.txt \\
        --enter textarea.input-box --wait-text "You said" --print-text

Steps run in the order given. Any wait that times out (`--timeout`, default
20 s) ends the run with exit status 1 and a message naming the step, after
saving `<last screenshot path or ./ui_check>.timeout.png` so you can see
what the page showed instead.

The browser comes from `--chrome-dir`, or the newest version under
`~/.local/opt/chrome-for-testing/`, unpacked from
https://googlechromelabs.github.io/chrome-for-testing/ (the `linux64`
`chrome-headless-shell` and `chromedriver` zips of one version).
"""

import argparse
import base64
import json
import os
import pathlib
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

# The W3C WebDriver key for an element reference in a response.
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"
# WebDriver's code points for the Enter and Shift keys.
ENTER = "\ue007"
SHIFT = "\ue008"
# Elements whose text is their value, not their content.
FIELDS = {"input", "textarea"}
# WebDriver reads code points in this range as keys, not text.
KEYS = range(0xE000, 0xF900)
DEFAULT_ROOT = pathlib.Path.home() / ".local/opt/chrome-for-testing"


class Failure(Exception):
    """A step failed; the message says which and why."""


LOOPBACK = {"127.0.0.1", "localhost", "::1"}


def local_http(url):
    """`url`, if it is http(s) on this machine; otherwise a Failure. The
    script opens pages and fetches links only from the local frontend and
    backend: never a file:// URL or another host."""
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in ("http", "https") or parts.hostname not in LOOPBACK:
        raise Failure(
            f"{url!r}: only http(s) URLs on this machine (localhost, "
            "127.0.0.1, [::1]) are opened or fetched"
        )
    return url


def version_key(path):
    """Sort `158.0.8127.107` numerically; anything else sorts first."""
    try:
        return tuple(int(part) for part in path.name.split("."))
    except ValueError:
        return ()


def find_browser(chrome_dir):
    """The (chrome-headless-shell, chromedriver) pair to use."""
    if chrome_dir is None:
        versions = sorted(
            (p for p in DEFAULT_ROOT.glob("*") if p.is_dir()), key=version_key
        )
        if not versions:
            raise Failure(
                f"no Chrome for Testing under {DEFAULT_ROOT}; unpack the "
                "linux64 chrome-headless-shell and chromedriver zips of one "
                "version there, or pass --chrome-dir"
            )
        chrome_dir = versions[-1]
    chrome_dir = pathlib.Path(chrome_dir)
    shell = chrome_dir / "chrome-headless-shell-linux64/chrome-headless-shell"
    driver = chrome_dir / "chromedriver-linux64/chromedriver"
    for binary in (shell, driver):
        if not os.access(binary, os.X_OK):
            raise Failure(f"not an executable: {binary}")
    return shell, driver


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Driver:
    """One chromedriver process and one browser session."""

    def __init__(self, shell, driver, window, no_sandbox, log_path):
        self.port = free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        self.log = open(log_path, "wb")
        self.process = subprocess.Popen(
            [str(driver), f"--port={self.port}"],
            stdout=self.log,
            stderr=subprocess.STDOUT,
        )
        self.session = None
        self._wait_ready()
        args = ["--headless", f"--window-size={window}"]
        if no_sandbox:
            args.append("--no-sandbox")
        capabilities = {
            "capabilities": {
                "alwaysMatch": {
                    "browserName": "chrome",
                    "goog:chromeOptions": {"binary": str(shell), "args": args},
                }
            }
        }
        try:
            created = self.call("POST", "/session", capabilities)
        except Failure as failure:
            if not no_sandbox and "Chrome instance exited" in str(failure):
                raise Failure(
                    f"{failure}; if this box blocks unprivileged user "
                    "namespaces (Ubuntu 23.10+ AppArmor), rerun with "
                    "--no-sandbox"
                )
            raise
        self.session = created["sessionId"]

    def _wait_ready(self, timeout=10):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise Failure(
                    f"chromedriver exited with {self.process.returncode}; "
                    f"see {self.log.name}"
                )
            try:
                if self.call("GET", "/status").get("ready"):
                    return
            except (urllib.error.URLError, ConnectionError):
                pass
            time.sleep(0.1)
        raise Failure(f"chromedriver not ready after {timeout} s")

    def call(self, method, path, body=None):
        """One WebDriver command; returns its `value`."""
        if self.session is not None and not path.startswith("/session") \
                and not path.startswith("/status"):
            path = f"/session/{self.session}{path}"
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(
            self.base + path,
            data=data,
            method=method,
            headers={"Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.load(response)["value"]
        except urllib.error.HTTPError as error:
            # WebDriver errors carry {"value": {"error", "message"}}.
            try:
                value = json.load(error)["value"]
                detail = f"{value.get('error')}: {value.get('message')}"
            except (ValueError, KeyError, TypeError):
                detail = str(error)
            raise Failure(f"{method} {path}: {detail.splitlines()[0]}")

    def find(self, selector):
        """The element matching `selector`, or None."""
        found = self.call(
            "POST", "/elements", {"using": "css selector", "value": selector}
        )
        return found[0][ELEMENT] if found else None

    def screenshot(self, path):
        png = base64.b64decode(self.call("GET", "/screenshot"))
        path = pathlib.Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(png)
        print(f"screenshot: {path.resolve()}")

    def close(self):
        if self.session is not None:
            try:
                self.call("DELETE", f"/session/{self.session}")
            except (Failure, urllib.error.URLError, ConnectionError):
                pass
        self.process.terminate()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
        self.log.close()


def wait_for(description, check, timeout):
    """Poll `check` until it returns something truthy, or fail."""
    deadline = time.monotonic() + timeout
    while True:
        result = check()
        if result:
            return result
        if time.monotonic() >= deadline:
            raise Failure(f"timed out after {timeout} s waiting for {description}")
        time.sleep(0.2)


def typed_lines(path):
    """The keys that type the text file at `path` into the chat's input box,
    where Enter sends the message and Shift+Enter breaks the line (the
    frontend's `onkeydown`: it sends on Enter unless Shift is down). Each
    line break is typed as Shift down, Enter, Shift up, so the message is not
    sent at its first newline. The file's final line break, if it has one,
    ends its last line and is not typed. A file WebDriver would not type as
    written is refused: a tab (typed as Tab, which moves the focus out of the
    box) or a code point WebDriver reads as a key."""
    text = pathlib.Path(path).read_text(encoding="utf-8")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    for number, line in enumerate(text.split("\n"), 1):
        if "\t" in line:
            raise Failure(f"{path}:{number}: a tab would be typed as the "
                          "Tab key, which leaves the input box")
        keys = [c for c in line if ord(c) in KEYS]
        if keys:
            raise Failure(f"{path}:{number}: U+{ord(keys[0]):04X} is a "
                          "WebDriver key, not text")
    if text.endswith("\n"):
        text = text[:-1]
    return text.replace("\n", SHIFT + ENTER + SHIFT)


def print_text(driver, selector, timeout):
    """Print the visible text (WebDriver's element text) of each element
    matching `selector`, or of the page's body, each under a `== ` line
    naming it, so the replies can be read without a screenshot. A textarea
    or input has no text of its own: its value is printed instead."""
    target = selector or "body"
    wait_for(f"selector {target!r}", lambda: driver.find(target), timeout)
    found = driver.call(
        "POST", "/elements", {"using": "css selector", "value": target}
    )
    for number, element in enumerate(found, 1):
        element = element[ELEMENT]
        if driver.call("GET", f"/element/{element}/name") in FIELDS:
            text = driver.call("GET", f"/element/{element}/property/value")
        else:
            text = driver.call("GET", f"/element/{element}/text")
        name = "page" if selector is None else f"{selector} [{number}/{len(found)}]"
        print(f"== {name}")
        print(text)
    sys.stdout.flush()


def page_has_text(driver, text):
    script = "return !!document.body && document.body.innerText.includes(arguments[0]);"
    return driver.call("POST", "/execute/sync", {"script": script, "args": [text]})


# Drop a file on an element the way a person's drag and drop does: a File in
# a DataTransfer, through dragenter, dragover and drop.
DROP_SCRIPT = """
const [selector, name, base64, type] = arguments;
const target = document.querySelector(selector);
if (!target) { return false; }
const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
const transfer = new DataTransfer();
transfer.items.add(new File([bytes], name, {type}));
for (const kind of ["dragenter", "dragover", "drop"]) {
  target.dispatchEvent(new DragEvent(kind, {
    bubbles: true, cancelable: true, dataTransfer: transfer,
  }));
}
return true;
"""


def run_step(driver, kind, values, timeout):
    if kind == "wait_css":
        (selector,) = values
        wait_for(f"selector {selector!r}", lambda: driver.find(selector), timeout)
    elif kind == "wait_text":
        (text,) = values
        wait_for(f"text {text!r}", lambda: page_has_text(driver, text), timeout)
    elif kind in ("type", "enter", "click"):
        selector = values[0]
        element = wait_for(
            f"selector {selector!r}", lambda: driver.find(selector), timeout
        )
        if kind == "click":
            driver.call("POST", f"/element/{element}/click", {})
        else:
            text = values[1] if kind == "type" else ENTER
            driver.call("POST", f"/element/{element}/value", {"text": text})
    elif kind == "type_file":
        selector, path = values
        try:
            keys = typed_lines(path)
        except (OSError, UnicodeDecodeError) as error:
            raise Failure(f"can't read {path}: {error}")
        element = wait_for(
            f"selector {selector!r}", lambda: driver.find(selector), timeout
        )
        driver.call("POST", f"/element/{element}/value", {"text": keys})
    elif kind == "print_text":
        print_text(driver, values[0] if values else None, timeout)
    elif kind == "drop":
        selector, path = values
        wait_for(f"selector {selector!r}", lambda: driver.find(selector), timeout)
        path = pathlib.Path(path)
        payload = base64.b64encode(path.read_bytes()).decode()
        kind_of = "application/json" if path.suffix == ".json" else ""
        args = [selector, path.name, payload, kind_of]
        if not driver.call("POST", "/execute/sync",
                           {"script": DROP_SCRIPT, "args": args}):
            raise Failure(f"nothing matches {selector!r} to drop on")
    elif kind == "save_href":
        selector, path = values
        element = wait_for(
            f"selector {selector!r}", lambda: driver.find(selector), timeout
        )
        href = driver.call("GET", f"/element/{element}/attribute/href")
        if not href:
            raise Failure(f"{selector!r} has no href")
        local_http(href)
        with urllib.request.urlopen(href, timeout=60) as response:
            data = response.read()
        path = pathlib.Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        print(f"saved {href} ({len(data)} bytes): {path.resolve()}")
    elif kind == "scroll_bottom":
        driver.call("POST", "/execute/sync", {
            "script": "window.scrollTo(0, document.body.scrollHeight);",
            "args": [],
        })
    elif kind == "sleep":
        time.sleep(float(values[0]))
    elif kind == "screenshot":
        driver.screenshot(values[0])
    else:
        raise AssertionError(kind)


class Step(argparse.Action):
    """Append `(step kind, values)` to one shared, ordered list."""

    def __call__(self, parser, namespace, values, option_string=None):
        if values is None:
            values = []
        elif isinstance(values, str):
            values = [values]
        namespace.steps.append((self.dest, values))


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description=__doc__.split("\n\n")[0],
        epilog="Steps (repeatable) run in the order given.",
    )
    parser.add_argument("url", help="the page to open")
    parser.set_defaults(steps=[])
    step = dict(action=Step, default=argparse.SUPPRESS)
    parser.add_argument("--wait-css", metavar="SELECTOR", **step,
                        help="wait until an element matches")
    parser.add_argument("--wait-text", metavar="TEXT", **step,
                        help="wait until the page's text contains TEXT")
    parser.add_argument("--type", nargs=2, metavar=("SELECTOR", "TEXT"), **step,
                        help="type TEXT into an element")
    parser.add_argument("--type-file", nargs=2, metavar=("SELECTOR", "PATH"),
                        **step, help="type a UTF-8 text file into an element, "
                                     "its line breaks as Shift+Enter (the "
                                     "final one left off)")
    parser.add_argument("--enter", metavar="SELECTOR", **step,
                        help="press Enter in an element")
    parser.add_argument("--click", metavar="SELECTOR", **step,
                        help="click an element")
    parser.add_argument("--drop", nargs=2, metavar=("SELECTOR", "FILE"), **step,
                        help="drop FILE on an element, as drag and drop does")
    parser.add_argument("--save-href", nargs=2, metavar=("SELECTOR", "PATH"),
                        **step, help="fetch an element's link (a Save "
                                     "button's download) into PATH")
    parser.add_argument("--scroll-bottom", nargs=0, **step,
                        help="scroll to the bottom of the page")
    parser.add_argument("--sleep", metavar="SECONDS", **step,
                        help="pause (for animations; prefer a wait)")
    parser.add_argument("--print-text", nargs="?", metavar="SELECTOR",
                        **step, help="print the visible text of the page, or "
                                     "of each element matching SELECTOR (a "
                                     "field's value)")
    parser.add_argument("--screenshot", metavar="PATH", **step,
                        help="save a PNG of the viewport")
    parser.add_argument("--timeout", type=float, default=20.0,
                        help="seconds each wait may take (default 20)")
    parser.add_argument("--window", default="1280,900",
                        help="window size as W,H (default 1280,900)")
    parser.add_argument("--chrome-dir",
                        help="a Chrome for Testing version directory "
                             f"(default: newest under {DEFAULT_ROOT})")
    parser.add_argument("--no-sandbox", action="store_true",
                        help="pass --no-sandbox to Chrome (needed where "
                             "unprivileged user namespaces are blocked)")
    parser.add_argument("--driver-log", default=None,
                        help="chromedriver's log file (default: beside the "
                             "first screenshot, else ./ui_check.driver.log)")
    return parser.parse_args(argv)


def main(argv):
    args = parse_args(argv)
    shots = [values[0] for kind, values in args.steps if kind == "screenshot"]
    stem = pathlib.Path(shots[0]).with_suffix("") if shots else pathlib.Path("ui_check")
    driver_log = args.driver_log or f"{stem}.driver.log"
    pathlib.Path(driver_log).parent.mkdir(parents=True, exist_ok=True)

    driver = None
    step = ("start", [])
    try:
        local_http(args.url)
        shell, chromedriver = find_browser(args.chrome_dir)
        driver = Driver(shell, chromedriver, args.window, args.no_sandbox, driver_log)
        step = ("open", [args.url])
        driver.call("POST", "/url", {"url": args.url})
        for step in args.steps:
            run_step(driver, *step, args.timeout)
    except Failure as failure:
        print(f"ui_check: step {step[0]} {step[1]}: {failure}", file=sys.stderr)
        if driver is not None and driver.session is not None:
            try:
                driver.screenshot(f"{stem}.timeout.png")
            except Failure:
                pass
        return 1
    finally:
        if driver is not None:
            driver.close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
