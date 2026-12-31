"""One Ledgerbook trial. Measure a fixed queue of four requests per wave."""

import json
import os
import pty
import selectors
import subprocess
import sys
import time
from contextlib import ExitStack
from pathlib import Path


def pressure():
    return int(subprocess.check_output(
        ["sysctl", "-n", "kern.memorystatus_vm_pressure_level"]))


def checksum(mib):
    result = 0
    for offset in range(0, 64 << 20, 4096):
        word = offset + (2 if offset < mib << 20 else 1)
        result = (result * 31 + word) % (1 << 64)
    return result


def launch(stack, argv, **kwargs):
    child = subprocess.Popen(argv, **kwargs)

    def close():
        if child.stdin:
            child.stdin.close()
        if child.poll() is None:
            child.terminate()
        try:
            child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
    stack.callback(close)
    return child


def start_model(stack):
    # A terminal keeps the JSON Lines reporter line-buffered. Wait for the
    # short decode before dispatching, then require overlap with the long one.
    master, slave = pty.openpty()
    stream = stack.enter_context(os.fdopen(master, "rb"))
    bench = Path(os.environ["RT"]) / "llama-b13580/llama-bench"
    with os.fdopen(slave, "wb") as output:
        child = launch(stack, [bench, "-m", os.environ["CR8ST_ASSET"],
                              "-p", "0", "-n", "8,64", "-r", "1",
                              "-o", "jsonl"], stdout=output)
    if json.loads(stream.readline())["n_gen"] != 8 or child.poll() is not None:
        raise RuntimeError("no live decode after warmup")
    return child, stream


def wave(workers, dirty, expected):
    arrivals = []
    peak = 0
    with selectors.DefaultSelector() as ready:
        start = time.monotonic_ns()
        for _ in range(4 // len(workers)):
            for child in workers:
                ready.register(child.stdout, selectors.EVENT_READ)
                child.stdin.write(f"{dirty}\n".encode())
                child.stdin.flush()
            charged = 0
            while ready.get_map():
                events = ready.select(timeout=1)
                if not events:
                    raise RuntimeError("wake timeout")
                for key, _ in events:
                    ready.unregister(key.fileobj)
                    reply, live = map(int, key.fileobj.readline().split())
                    if reply != expected or live <= 0:
                        raise RuntimeError("incorrect checksum or missing live charge")
                    arrivals.append(time.monotonic_ns() - start)
                    charged += live
            peak = max(peak, charged)
    return arrivals, peak


def run(policy, dirty, control):
    width = {"alone": 0, "serial": 1, "two": 2, "four": 4, "prepared": 4}[policy]
    root = Path(os.environ["V"])
    args = ["target/release/examples/clone", "worker", "--image", root / "base.img",
            "--snapshot", root / "parent", "--checked", os.environ["CHECKED"],
            "--prepare", str(int(policy == "prepared"))]
    expected = checksum(dirty)
    with ExitStack() as stack:
        if pressure() != 1:
            raise RuntimeError("elevated pressure before launch")
        workers = [launch(stack, args, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                   for _ in range(width)]
        for child in workers:
            if child.stdout.readline() != b"ready\n":
                raise RuntimeError("worker failed to warm")
        if not control:
            model, stream = start_model(stack)
        before = pressure()
        if before != 1:
            raise RuntimeError("elevated pressure before dispatch")
        first, replies, peak = [], [], 0
        if workers:
            for _ in range(20):
                times, live = wave(workers, dirty, expected)
                first.append(times[0])
                replies.extend(times)
                peak = max(peak, live)
        after = pressure()
        decode = 0
        if not control:
            if model.poll() is not None:
                raise RuntimeError("decode ended before last reply")
            result = json.loads(stream.readline())
            if model.wait() or result["n_gen"] != 64:
                raise RuntimeError("missing final decode")
            decode = result["avg_ns"]
        return dict(first_us=sorted(first)[9] / 1000 if width else 0,
                    p95_us=sorted(replies)[75] / 1000 if width else 0,
                    charge_mib=peak / (1 << 20), replies=len(replies),
                    failures=80 - len(replies) if width else 0,
                    pressure=max(before, after), decode_ns=decode)


if __name__ == "__main__":
    print(json.dumps(run(sys.argv[1], int(sys.argv[2]), "--control" in sys.argv)))
