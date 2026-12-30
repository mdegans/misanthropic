#!/usr/bin/env python3
"""Fill the corpus of every fuzz target from the captured test data, and write
the dictionaries. Only this script is in the repository, not what it makes.

Run it as often as you like: a seed is named by what is in it, so nothing is
added twice, and what the fuzzers found stays."""

import hashlib
import json
import re
import struct
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE.parent / "test" / "data"
CORPUS = HERE / "corpus"
DICT = HERE / "dict"

# How the text is cut, for the targets that take a number first
CUTS = [1, 3, 64, 255]


def seed(target, *parts):
    data = b"".join(p.encode() if isinstance(p, str) else p for p in parts)
    folder = CORPUS / target
    folder.mkdir(parents=True, exist_ok=True)
    name = "seed-" + hashlib.sha256(data).hexdigest()[:16]
    (folder / name).write_bytes(data)


def nodes(value):
    """Every value in a JSON value, itself first."""
    yield value
    if isinstance(value, dict):
        value = list(value.values())
    if isinstance(value, list):
        for child in value:
            yield from nodes(child)


def one_line(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def quoted(word):
    """A word as a libFuzzer dictionary has it."""
    return '"%s"' % "".join(
        chr(b) if 32 <= b < 127 and b not in b'"\\' else "\\x%02x" % b
        for b in word.encode()
    )


def shorter(payloads):
    """A stream of the same events, with the deltas of a block in at most three
    pieces: a whole answer that is short enough to be worth mutating."""
    events = []
    for payload in payloads:
        try:
            event = json.loads(payload)
        except json.JSONDecodeError:
            return payloads
        delta = event.get("delta", {})
        texts = [k for k in ("text", "partial_json", "thinking") if k in delta]
        before = events[-3:]
        if len(before) == 3 and texts and all(
            e["type"] == event["type"]
            and e["index"] == event["index"]
            and e["delta"].keys() == delta.keys()
            for e in before
        ):
            before[-1]["delta"][texts[0]] += delta[texts[0]]
        else:
            events.append(event)
    return [one_line(event) for event in events]


def dictionary(name, words):
    DICT.mkdir(exist_ok=True)
    lines = sorted({quoted(word) for word in words if word})
    (DICT / f"{name}.dict").write_text("\n".join(lines) + "\n")


# The data: recordings as lists of lines, and everything else as values
recordings, values, requests = [], [], {}
for path in sorted(DATA.rglob("*")):
    if path.suffix not in (".json", ".jsonl", ".txt"):
        continue
    text = path.read_text()
    if path.name.endswith(".sse.stream.jsonl"):
        recordings.append(text.splitlines())
    elif path.suffix == ".txt":
        data = re.findall(r"^data: ?(.*)$", text, re.M)
        recordings.append(['{"Ok":%s}' % line for line in data])
        for cut in CUTS:
            for target in ("sse", "stream"):
                seed(target, bytes([cut]), text)
    elif path.suffix == ".jsonl":
        values += [json.loads(line) for line in text.splitlines()]
        for which in (4, 5):
            seed("client", bytes([which, 0, 0]), text)
    else:
        value = json.loads(text)
        values.append(value)
        if "requests" in path.parts:
            requests[path.stem] = value
assert recordings and values and requests, f"no data in {DATA}"

events = []
for lines in recordings:
    seed("events", "\n".join(lines))
    payloads = [re.sub(r'^\{"(Ok|Err)":(.*)\}$', r"\2", line) for line in lines]
    short = shorter(payloads)
    seed("events", "\n".join('{"Ok":%s}' % data for data in short))
    wire = "".join(f"event: e\ndata: {data}\n\n" for data in short)
    for cut in CUTS:
        seed("stream", bytes([cut]), wire)
    seed("sse", b"\x07", wire)
    seed("client", bytes([2, 0, 1]), wire)
    for data in payloads:
        try:
            events.append(json.loads(data))
        except json.JSONDecodeError:
            pass

replies = []
for value in values:
    seed("response", one_line(value))
    for which in range(12):
        # Each call: its success, and an error of the API's, cut off
        seed("client", bytes([which, 0, 0]), one_line(value))
        if "error" in value:
            seed("client", bytes([which, 3, 12]), one_line(value))
    if isinstance(value, dict) and value.get("type") == "message":
        replies.append(value)
seed("client", bytes([0, 6, 2]), "<html>x-api-key: @KEY@ 502 Bad Gateway")
seed("client", bytes([0, 6, 16]), '{"token":"@KEY@","url":"@KEY@"}')
seed("client", bytes([2, 0, 33]), 'data: {"type":"@KEY@"}\n\n')
for which in (0, 2, 9):
    for how in (0, 3, 6):
        seed("client", bytes([which, how, 0]), "@REQUEST@")
        seed("client", bytes([which, how, 2]), 'You sent: "@REQUEST@')
        seed("client", bytes([which, how, 0]), '{"got":"@QUOTED@"}')
        error = '{"type":"error","error":{"type":"x","message":"@QUOTED@"}}'
        seed("client", bytes([which, how, 0]), error)
    seed("client", bytes([which, 0, 65]), "data: @REQUEST@\n\n")

for value in values + events:
    for node in nodes(value):
        if not isinstance(node, dict):
            continue
        if node.get("type") in ("succeeded", "errored", "canceled"):
            seed("response", one_line(node))
        if "input" in node and "name" in node:
            seed("commands", one_line(node))
            seed("commands", one_line(node["input"]))
            seed("files", one_line(node["input"]))
            seed("items", b"\x05", one_line(node["input"]))
        if node.get("role") in ("user", "assistant") and "content" in node:
            message = {"role": node["role"], "content": node["content"]}
            seed("render", b"\xff\xff", one_line(message))
for event in events:
    seed("response", one_line(event))

for request in requests.values():
    seed("prompt", one_line(request))
    seed("render", b"\x00\x00", one_line(request))
    for reply in replies[::7]:
        seed("prompt", one_line(request), "\n", one_line(reply))

for text in (
    '{"items":[{"a":1},"two",3,[4],null,{"b":{"c":[5]}}],"more":[6]}',
    '{"a":{"b":[1]},"c":"[","items":[1.5e3 , true]}',
    '[{"q":"\\"]"},"é", -1]',
):
    for cut in range(0, len(text) + 1, 5):
        seed("items", bytes([cut]), text)


def chunk(delta, reason=None):
    choice = {"index": 0, "delta": delta, "finish_reason": reason}
    return one_line({"id": "c", "model": "m", "choices": [choice]})


def called(index, **function):
    return {"tool_calls": [{"index": index, "id": "i", "function": function}]}


seed(
    "openai",
    "\n".join(
        [
            chunk({"role": "assistant", "content": "Hel"}),
            "data: " + chunk({"content": "lo"}),
            chunk(called(0, name="add", arguments='{"a":')),
            chunk(called(0, arguments="1}")),
            chunk(called(4294967295, name="cut", arguments='{"b"')),
            chunk({}, "tool_calls"),
        ]
    ),
)
call = {"name": "add", "arguments": '{"a":1}'}
call = {"id": "i", "type": "function", "function": call}
for content in ("Hi", None, [{"type": "text", "text": "Hi"}]):
    message = {"role": "assistant", "content": content, "tool_calls": [call]}
    choice = {"index": 0, "message": message, "finish_reason": "stop"}
    seed("openai", one_line({"id": "c", "choices": [choice], "model": "m"}))

TAGS = ["thinking", "think", "inner-voice", "thought"]
for which in range(8):
    for tag in TAGS:
        text = f"Hi <{tag}>hm</{tag}> yes </think> <think>"
        seed("cot", bytes([which]), text)
    seed("cot", bytes([which]), "a|b||c é思考è🤔🤓 aaaaa <th</think>t> <b>x</a>")

for text in (
    "# Title {a/onclick=x}\n\nsub {#a/onclick=x .b\"onclick=x}\n---",
    "# Title {#id .class onclick=x key=value}\n\n[a](javascript:x) <b onclick=x>",
    "![i](data:image/png;base64,AA) <https://a.b> [r]\n\n[r]: vbscript:x 't'",
    "| a | b |\n|:-|-:|\n| 1 | `2` |\n\n- [ ] do\n- [x] done\n\n~~no~~ $x$ $$y$$",
    "> [!NOTE]\n> hm[^1]\n\n[^1]: note\n\nterm\n: meaning\n\n~a~ ^b^ [[wiki|w]]",
    '```html"onload=x\n<script>x</script>\n```\n\n<script>\nx\n</script>\n\n***',
    "---\ntitle: x\n---\n\n<think>*hm*</think> 1. one\n   1. two",
):
    for options in (0, 0x40, 0xFFFF):
        seed("render", struct.pack("<H", options), text)

NOTE = "/memories/notes.md"
FILES = [
    {"command": "create", "path": NOTE, "file_text": "one\ntwo\n"},
    {"command": "create", "path": "notes.md", "file_text": "one\r\ntwo"},
    {"command": "view", "path": "/memories"},
    {"command": "view", "path": "", "view_range": [1, -1]},
    {"command": "view", "path": "notes.md", "view_range": [2, 1]},
    {"command": "str_replace", "path": NOTE, "old_str": "e", "new_str": "é"},
    {"command": "str_replace", "path": "notes.md", "old_str": "", "new_str": "x"},
    {"command": "insert", "path": NOTE, "insert_line": 1, "insert_text": "x"},
    {"command": "rename", "old_path": NOTE, "new_path": "/memories/a/b.md"},
    {"command": "delete", "path": "/memories/a"},
    {"command": "delete", "path": "/memories/../../x.md"},
    {"command": "delete", "path": "@OUTSIDE@"},
    {"command": "view", "path": "@OUTSIDE@/work"},
    {"command": "rename", "old_path": NOTE, "new_path": "@OUTSIDE@/x.md"},
]
seed("files", "\n".join(map(one_line, FILES)))
for command in FILES:
    seed("files", "\n".join(map(one_line, FILES[:2] + [command])))
    seed("commands", one_line(command))
for command in (
    {"command": "ls", "background": True},
    {"restart": True},
    {"action": "left_click", "coordinate": [1, 2], "text": "ctrl"},
    {"action": "zoom", "region": [0, 1, 2, 3]},
    {"name": "navigate", "url": "https://example.com"},
    {"name": "wait", "duration": 1.5},
):
    seed("commands", one_line(command))

# Names of fields and the short words they hold: types, roles, reasons
words = set()
for value in values + events:
    for node in nodes(value):
        if isinstance(node, dict):
            words.update(node)
            words.update(v for v in node.values() if isinstance(v, str))
words = {w for w in words if re.fullmatch(r"[a-z][a-z0-9_-]{1,40}", w)}
strings = {'"%s"' % word for word in words}
JSON = {'{"', '"}', "[]", "{}", "null", "true", "1e999"}
JSON |= {"\\" + escape for escape in ("u0000", "ud800", "n", '"')}
WRAPPED = {'{"Ok":', '{"Err":', "@KEY@", "@REQUEST@", "@QUOTED@", "@OUTSIDE@", "/memories/"}
dictionary("json", strings | JSON | WRAPPED)
SSE = {"data: ", "event: ", "id: ", "retry: ", "\r\n\r\n", "\N{BOM}"}
dictionary("sse", strings | SSE)
dictionary("cot", {f"{t}{tag}>" for t in ("<", "</") for tag in TAGS})
dictionary(
    "render",
    {"javascript:", "vbscript:", "data:", "file:", "data:image/png", "&#x6a;"}
    | {" {", "onclick=", "/onclick=", "href=", "src=", "](", "![", "]: ", "[^"}
    | {"<script>", "</script>", "<!--", "```", "$$", "~~", "[[", "> [!NOTE]"}
    | {"| - |", "&Tab;", "\\\n", "<think>", "</think>", "\x0c", "\t"},
)

for folder in sorted(CORPUS.iterdir()):
    seeds = sum(1 for _ in folder.glob("seed-*"))
    print(f"{folder.name}: {seeds} seeds")
