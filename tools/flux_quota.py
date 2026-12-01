#!/usr/bin/env python3
"""Run a trusted Flux script under Linux process quotas, not a security sandbox."""
import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import selectors
import shutil
import signal
import subprocess
import sys
from time import monotonic


@dataclass
class Outcome:
    status: int
    stdout: bytes
    stderr: bytes
    stopped: str | None = None


def worker(cpu, address_bytes, argv):
    import resource

    def tighten(which, soft, hard):
        old_soft, old_hard = resource.getrlimit(which)
        if old_hard != resource.RLIM_INFINITY:
            hard = min(hard, old_hard)
        if old_soft != resource.RLIM_INFINITY:
            soft = min(soft, old_soft)
        resource.setrlimit(which, (min(soft, hard), hard))

    tighten(resource.RLIMIT_CPU, cpu, cpu + 1)
    tighten(resource.RLIMIT_AS, address_bytes, address_bytes)
    tighten(resource.RLIMIT_CORE, 0, 0)
    os.execv(argv[0], argv)


def run_quota(argv, *, wall_seconds, cpu_seconds, address_bytes, output_bytes,
              interrupted=lambda: None):
    """Bound one foreground command; the caller supplies a trusted executable."""
    if sys.platform != "linux":
        raise OSError("process quota supervisor requires Linux")
    deadline = monotonic() + wall_seconds
    child = subprocess.Popen(
        [sys.executable, "-I", str(Path(__file__).resolve()), "--_worker",
         str(cpu_seconds), str(address_bytes), *argv],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
        close_fds=True,
    )
    stopped = None
    stop_status = 125
    received = 0
    buffers = (bytearray(), bytearray())
    completed = False
    def time_left():
        nonlocal stopped, stop_status
        sig = interrupted()
        left = deadline - monotonic()
        if sig is not None:
            stopped, stop_status = f"interrupted by {sig.name}", 128 + sig
        elif left <= 0:
            stopped, stop_status = "wall deadline exceeded", 124
        return max(0, min(0.1, left))

    try:
        with selectors.DefaultSelector() as events:
            for ix, stream in enumerate((child.stdout, child.stderr)):
                events.register(stream, selectors.EVENT_READ, ix)
            while events.get_map() and stopped is None:
                available = time_left()
                if stopped is not None:
                    break
                for key, _ in events.select(available):
                    left = output_bytes - received
                    chunk = os.read(key.fd, min(65536, left + 1))
                    if not chunk:
                        events.unregister(key.fileobj)
                        continue
                    buffers[key.data].extend(chunk[:left])
                    received += min(left, len(chunk))
                    if len(chunk) > left:
                        stopped = "combined child output limit exceeded"
                        break
        while stopped is None:
            available = time_left()
            if stopped is not None:
                break
            try:
                status = child.wait(timeout=available)
            except subprocess.TimeoutExpired:
                continue
            completed = True
            break
    finally:
        if not completed:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        child.stdout.close()
        child.stderr.close()
        if not completed:
            # A kernel-blocked child may take time to respond to SIGKILL.
            try:
                child.wait(timeout=0.25)
            except subprocess.TimeoutExpired:
                pass
    if stopped:
        status = stop_status
    elif status < 0:
        status = 128 - status
    return Outcome(status, bytes(buffers[0]), bytes(buffers[1]), stopped)


def main():
    if sys.argv[1:2] == ["--_worker"]:
        try:
            worker(int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:])
        except (OSError, ValueError) as error:
            print(f"flux quota worker: {error}", file=sys.stderr)
            return 125
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--flux", default="flux", help="trusted Flux executable")
    parser.add_argument("--wall-seconds", type=float, default=10)
    parser.add_argument("--cpu-seconds", type=int, default=5)
    parser.add_argument("--address-mib", type=int, default=512)
    parser.add_argument("--output-bytes", type=int, default=1_048_576)
    parser.add_argument("script", type=Path)
    parser.add_argument("arguments", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not (0 < args.wall_seconds <= 86400 and 0 < args.cpu_seconds <= 86400
            and 0 < args.address_mib <= 1_048_576 and 0 <= args.output_bytes <= 67_108_864):
        parser.error("invalid or out-of-range quota")
    command = shutil.which(args.flux)
    if command is None:
        parser.error("Flux executable not found")
    tail = args.arguments
    if tail[:1] == ["--"]:
        tail = tail[1:]
    received_signal = None

    def record_signal(sig, _frame):
        nonlocal received_signal
        if received_signal is None:
            received_signal = signal.Signals(sig)

    previous = {sig: signal.signal(sig, record_signal)
                for sig in (signal.SIGINT, signal.SIGTERM)}
    try:
        result = run_quota(
            [str(Path(command).resolve()), str(args.script.resolve(strict=True)),
             *(["--", *tail] if tail else [])],
            wall_seconds=args.wall_seconds, cpu_seconds=args.cpu_seconds,
            address_bytes=args.address_mib * 1024 * 1024, output_bytes=args.output_bytes,
            interrupted=lambda: received_signal,
        )
    except OSError as error:
        print(f"flux quota: {error}", file=sys.stderr)
        return 125
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)
    sys.stdout.buffer.write(result.stdout)
    sys.stderr.buffer.write(result.stderr)
    if result.stopped:
        sys.stderr.buffer.write(f"flux quota: {result.stopped}\n".encode())
    return result.status


if __name__ == "__main__":
    raise SystemExit(main())
