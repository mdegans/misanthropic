#!/usr/bin/env python3
"""Run the fuzz targets, several at once, until the time is up. A crash doesn't
stop it: the input is kept, and the target goes on.

    fuzz/run.py --jobs 12 --hours 10 [--dir DIR] [TARGET ...]
    fuzz/run.py --jobs 4 --each 60      a minute for each target

Everything is in DIR (default: fuzz/night/<date>):

    summary.txt          what was found so far, by where it panicked
    crashes/<target>/    the inputs; run one again with
                         cargo +nightly fuzz run <target> <file>
    logs/<target>.log    what libFuzzer said

What the targets learned stays in fuzz/corpus. Stop it early with ctrl-c: the
summary is written all the same. The exit code is 1 if anything was found, or
if a target did not run as it should."""

import argparse
import collections
import math
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
CRATE = HERE.parent

# The dictionary of each target, and the longest input that is worth its time
TARGETS = {
    "sse": ("sse", 4096),
    "stream": ("sse", 8192),
    "events": ("json", 8192),
    "items": ("json", 2048),
    "response": ("json", 8192),
    "prompt": ("json", 8192),
    "openai": ("json", 8192),
    "cot": ("cot", 2048),
    "render": ("render", 4096),
    "commands": ("json", 4096),
    "files": ("json", 4096),
    "client": ("json", 8192),
}
# Seconds a target runs before the next has its turn
TURN = 900
# Seconds after which an input is a hang
TIMEOUT = 10
# Megabytes above which an input takes too much memory
MEMORY = 4096
# Free space, in bytes, below which it stops rather than fill the disk
SPACE = 5 * 2**30

# Inputs looked at after a turn. A bug that is easy to reach makes thousands.
LOOK = 100

PANIC = re.compile(r"panicked at (.*:\d+:\d+):\n(.*)")
ERROR = re.compile(r"ERROR: .*")


class Night:
    """What the threads share."""

    def __init__(self, folder, targets, hours, scratch, most=math.inf):
        self.folder, self.targets, self.scratch = folder, targets, scratch
        self.started = time.time()
        self.end = self.started + hours * 3600
        self.stop = threading.Event()
        self.lock = threading.Lock()
        # How many turns there were, and the most there are to be
        self.turns, self.most = 0, most
        self.notes = set()
        # Where, by input: (target, place, what it said)
        self.looked = {}

    def env(self):
        return os.environ | {"TMPDIR": self.scratch, "RUST_BACKTRACE": "0"}

    def work(self, turn):
        """One job: a turn of one target after the other."""
        while not self.stop.is_set() and time.time() < self.end - 1:
            with self.lock:
                if self.turns >= self.most:
                    return
                target = self.targets[self.turns % len(self.targets)]
                self.turns += 1
            seconds = max(1, int(min(turn, self.end - time.time())))
            began = time.time()
            self.fuzz(target, seconds)
            # Crashes are ignored: this one could not run at all
            if not self.stop.is_set() and time.time() - began < seconds / 2:
                self.notes.add(f"{target} ended early, see its log.")
                self.stop.wait(5)
            self.look(target)
            self.summary()
            if shutil.disk_usage(self.folder).free < SPACE:
                self.notes.add("Stopped early: the disk is almost full.")
                self.stop.set()

    def fuzz(self, target, seconds):
        dictionary, longest = TARGETS[target]
        command = [
            "nice",
            self.folder / "bin" / target,
            HERE / "corpus" / target,
            "-fork=1",
            "-ignore_crashes=1",
            "-ignore_ooms=1",
            "-ignore_timeouts=1",
            f"-max_total_time={seconds}",
            f"-timeout={TIMEOUT}",
            f"-rss_limit_mb={MEMORY}",
            f"-max_len={longest}",
            f"-dict={HERE / 'dict' / dictionary}.dict",
            f"-artifact_prefix={self.folder / 'crashes' / target}/",
        ]
        with open(self.folder / "logs" / f"{target}.log", "ab") as log:
            process = subprocess.Popen(
                command,
                stdout=log,
                stderr=log,
                cwd=self.scratch,
                env=self.env(),
                # Its own group, so that its children stop with it
                start_new_session=True,
            )
        while process.poll() is None:
            if self.stop.wait(1):
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()

    def look(self, target):
        """Run the new inputs again, one by one, for what they do."""
        inputs = [
            path
            for path in (self.folder / "crashes" / target).iterdir()
            if path not in self.looked
        ]
        inputs.sort(key=lambda path: path.stat().st_size)
        for path in inputs[:LOOK]:
            command = [self.folder / "bin" / target, path]
            command += [f"-timeout={TIMEOUT}", f"-rss_limit_mb={MEMORY}"]
            try:
                said = subprocess.run(
                    command,
                    capture_output=True,
                    cwd=self.scratch,
                    env=self.env(),
                    timeout=3 * TIMEOUT,
                )
                failed, said = said.returncode, said.stderr
            except subprocess.TimeoutExpired as error:
                failed, said = 1, error.stderr or b""
            said = said.decode(errors="replace")
            if panic := PANIC.search(said):
                place, message = panic.groups()
            elif error := ERROR.search(said):
                place = re.sub(r"0x[0-9a-f]+|\d+", "N", error[0])
                message = ""
            else:
                place = "?" if failed else "nothing, when run again"
                message = said[-300:] if failed else ""
            self.looked[path] = (target, place, message)

    def summary(self):
        """Say what was found, once for each place: how often, the shortest
        input, and what it said."""
        with self.lock:
            places = collections.defaultdict(list)
            for path, (target, place, message) in self.looked.copy().items():
                places[target, place].append((path, message))
            kept = list((self.folder / "crashes").glob("*/*"))
            hours = (time.time() - self.started) / 3600
            text = [" ".join([f"{hours:.1f} hours.", *sorted(self.notes)])]
            text.append(f"{len(kept)} inputs kept, {len(places)} places.")
            if unseen := len(set(kept) - set(self.looked)):
                text.append(f"{unseen} of the inputs were not run again.")
            for (target, place), hits in sorted(
                places.items(), key=lambda item: -len(item[1])
            ):
                path, message = min(hits, key=lambda h: h[0].stat().st_size)
                text.append(f"\n{target}: {place}")
                text.append(f"  {len(hits)} times: {message[:300]}\n  {path}")
            (self.folder / "summary.txt").write_text("\n".join(text) + "\n")
            return len(kept)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("targets", nargs="*", default=[], metavar="TARGET")
    parser.add_argument("--jobs", type=int, default=12)
    time_for = parser.add_mutually_exclusive_group()
    time_for.add_argument("--hours", type=float, default=10)
    time_for.add_argument("--each", type=float, metavar="SECONDS")
    parser.add_argument("--dir", type=Path)
    asked = parser.parse_args()
    targets = asked.targets or list(TARGETS)
    if unknown := set(targets) - set(TARGETS):
        parser.error(f"no such target: {', '.join(sorted(unknown))}")
    if asked.jobs < 1:
        parser.error("--jobs has to be at least 1")
    if asked.each:
        asked.hours = asked.each * len(targets) / asked.jobs / 3600

    folder = asked.dir or HERE / "night" / time.strftime("%Y-%m-%d-%H%M%S")
    folder = folder.resolve()
    for name in ("bin", "logs"):
        (folder / name).mkdir(parents=True, exist_ok=True)
    build = ["cargo", "+nightly", "fuzz", "build"]
    subprocess.run(build, cwd=CRATE, check=True)
    subprocess.run([sys.executable, HERE / "seeds.py"], check=True)
    # Copies, so that a build during the night changes nothing here
    host = subprocess.run(
        ["rustc", "+nightly", "--print", "host-tuple"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    for target in targets:
        (folder / "crashes" / target).mkdir(parents=True, exist_ok=True)
        built = HERE / "target" / host / "release" / target
        shutil.copy2(built, folder / "bin" / target)

    # Each target gets the same time, also if there is less than a turn each
    share = asked.hours * 3600 * asked.jobs / len(targets)
    turn = share / max(1, round(share / TURN))
    if not asked.each:
        turn = min(turn, asked.hours * 3600)
    print(f"{asked.jobs} jobs, {asked.hours:.2f} hours: {folder}", flush=True)

    # In memory if there is a place for that: the `files` target writes a lot
    memory = Path("/dev/shm")
    place = memory if memory.is_dir() else None
    with tempfile.TemporaryDirectory(
        prefix="misan-fuzz-", dir=place, ignore_cleanup_errors=True
    ) as scratch:
        if asked.each:
            # By turns, not by the clock: none is left out if one runs over
            most = len(targets) * round(share / turn)
            night = Night(folder, targets, math.inf, scratch, most)
        else:
            night = Night(folder, targets, asked.hours, scratch)
        for number in (signal.SIGINT, signal.SIGTERM):
            signal.signal(number, lambda *_: night.stop.set())
        jobs = [
            threading.Thread(target=night.work, args=[turn])
            for _ in range(asked.jobs)
        ]
        # So that it is there, and says how far it is, from the start
        night.summary()
        for job in jobs:
            job.start()
        for job in jobs:
            job.join()
    if night.stop.is_set():
        night.notes.add("Stopped early.")
    if missed := targets[night.turns :]:
        night.notes.add(f"Never run, for lack of time: {', '.join(missed)}.")
    kept = night.summary()
    print((folder / "summary.txt").read_text())
    return 1 if kept or night.notes else 0


if __name__ == "__main__":
    sys.exit(main())
