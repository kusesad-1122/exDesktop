"""Validate and measure a packaged exDesktop-rs.app from an isolated macOS directory."""

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time


DYLIBS = {"libtdjson.dylib", "libssl.3.dylib", "libcrypto.3.dylib", "libz.1.dylib"}
DEVELOPER_PATH = re.compile(r"/Users/|/opt/|/usr/local/|\.pixi|vendor/tdlib")


def check(condition, message):
    if not condition:
        raise SystemExit(message)


def cpu_seconds(value):
    seconds = 0
    if "-" in value:
        days, value = value.split("-", 1)
        seconds = int(days) * 86400
    clock = 0
    for unit in value.split(":"):
        clock = clock * 60 + float(unit)
    return seconds + clock


class Verification:
    def __init__(self, root, evidence):
        self.root = root
        self.evidence = evidence
        self.commands = evidence / "bundle-results.tsv"
        (root / "home").mkdir()
        (root / "tmp").mkdir()
        self.env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(root / "home"),
            "TMPDIR": str(root / "tmp"),
            "LC_ALL": "C",
        }
        self.commands.write_text("exit\ttest\tcommand\n")

    def record(self, code, name, command):
        row = f"{code}\t{name}\t{shlex.join(map(str, command))}"
        print(row, flush=True)
        with self.commands.open("a") as table:
            table.write(row + "\n")
        check(code == 0, f"{name} exited {code}")

    def run(self, name, command, *, cwd=None, env=None):
        log = self.evidence / f"{name}.log"
        with log.open("w") as output:
            status = subprocess.run(
                command, cwd=cwd or self.root, env=env or self.env,
                stdout=output, stderr=subprocess.STDOUT, timeout=90, check=False,
            ).returncode
        self.record(status, name, command)
        return log.read_text()

    def app_env(self, name, **settings):
        return self.env | {
            "EXD_DATA_DIR": str(self.root / f"data-{name}"),
            "EXD_MEDIA_FIXTURE_DIR": str(self.root / "media"),
        } | settings

    def measure(self, name, binary, args, ready=None):
        command = [binary, *args]
        log = self.evidence / f"{name}.log"
        started = time.monotonic()
        rows = []
        ready_at = None
        focused = False
        with log.open("w") as output, subprocess.Popen(
            command, cwd=self.root, env=self.app_env(name),
            stdout=output, stderr=subprocess.STDOUT,
        ) as process:
            try:
                while process.poll() is None:
                    elapsed = time.monotonic() - started
                    check(elapsed < 75, f"{name} ran past its measurement deadline")
                    trace = log.read_text(errors="replace") if ready else ""
                    if ready and not focused and "window_first_present" in trace:
                        self.run(f"{name}-foreground", [
                            "/usr/bin/osascript", "-e",
                            'tell application "System Events" to set frontmost of '
                            f'first application process whose unix id is {process.pid} to true',
                        ])
                        focused = True
                    sample = subprocess.run(
                        ["/bin/ps", "-p", str(process.pid), "-o", "rss=,time="],
                        capture_output=True, text=True, check=False,
                    ).stdout.split()
                    if len(sample) == 2:
                        rows.append((elapsed, int(sample[0]), cpu_seconds(sample[1])))
                    if ready and ready_at is None and ready in trace:
                        ready_at = elapsed
                    time.sleep(0.25)
                status = process.wait()
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=10)
                (self.evidence / f"{name}-samples.tsv").write_text(
                    "elapsed_s\trss_kib\tcpu_s\n"
                    + "".join(f"{when:.3f}\t{rss}\t{cpu:.3f}\n" for when, rss, cpu in rows)
                )
        self.record(status, name, command)
        trace = log.read_text()
        check("backend=Metal" in trace and "validation_errors=0" in trace, f"{name}: Metal log unavailable")
        first = re.search(r"window_first_present elapsed_ms=([\d.]+)", trace)
        check(first, f"{name}: no recorded first present")
        result = {"first_present_ms": float(first[1])}
        if ready:
            check(ready_at is not None, f"{name}: readiness never observed")
            # Startup and initial TDLib work settle before this fixed idle window.
            window = [row for row in rows if ready_at + 10 <= row[0] <= ready_at + 24]
            check(len(window) >= 36, f"{name}: not enough idle samples")
            duration = window[-1][0] - window[0][0]
            result |= {
                "idle_samples": len(window),
                "idle_seconds": round(duration, 3),
                "peak_idle_rss_mib": round(max(row[1] for row in window) / 1024, 3),
                "average_idle_cpu_pct": round(100 * (window[-1][2] - window[0][2]) / duration, 3),
            }
            check(result["peak_idle_rss_mib"] <= 150, f"{name}: idle RSS over 150 MiB")
            check(result["average_idle_cpu_pct"] < 1, f"{name}: idle CPU over 1%")
        elif rows:
            result["peak_sampled_rss_mib"] = round(max(row[1] for row in rows) / 1024, 3)
        return result


def verify_macho(run, app):
    paths = [Path("Contents/MacOS/exd-desktop")]
    paths += [Path("Contents/Frameworks") / name for name in sorted(DYLIBS)]
    found = set()
    for path in app.rglob("*"):
        if not path.is_file():
            continue
        with path.open("rb") as file:
            magic = file.read(4).hex()
        if magic in {"feedfacf", "cffaedfe", "feedface", "cefaedfe", "cafebabe", "cafebabf"}:
            found.add(path.relative_to(app))
    check(found == set(paths), f"unexpected Mach-O paths {found}")
    for path in paths:
        name = path.name
        linked = run.run(f"macho-{name}-linked", ["/usr/bin/otool", "-L", path], cwd=app)
        loads = run.run(f"macho-{name}-loads", ["/usr/bin/otool", "-l", path], cwd=app)
        check(not DEVELOPER_PATH.search(linked + loads), f"nonportable path in {name}")
        if name == "exd-desktop":
            rpaths = re.findall(r"cmd LC_RPATH\s+cmdsize \d+\s+path (.*?) \(offset", loads)
            check(rpaths == ["@executable_path/../Frameworks"], f"unexpected desktop rpaths {rpaths}")
    return paths


def verify(run, app):
    paths = verify_macho(run, app)
    binary = app / paths[0]
    run.run("codesign-isolated", ["/usr/bin/codesign", "--verify", "--deep", "--strict", "--verbose=2", app])
    dyld = run.run(
        "check-tdlib",
        [binary, "--check-tdlib"],
        env=run.app_env("tdlib", DYLD_PRINT_LIBRARIES="1"),
    )
    check("updateOption(version)=1.8.72" in dyld, "unexpected TDLib probe result")
    for name in sorted(DYLIBS):
        hits = [line.split("> ", 1)[-1] for line in dyld.splitlines()
                if line.endswith("/" + name) and line.startswith("dyld[")]
        # Apple frameworks may independently load the system zlib from the shared cache.
        non_system = [path for path in hits if not path.startswith(("/usr/lib/", "/System/Library/"))]
        expected = str(app / "Contents/Frameworks" / name)
        check(non_system == [expected], f"unexpected non-system dyld location for {name}")
    for name, args in [
        ("dry-smoke", ["--dry-smoke", "--with-tgws"]),
        ("check-gpu", ["--check-gpu"]),
        ("check-media-gpu", ["--check-media-gpu"]),
        ("check-plugins", ["--check-plugins"]),
    ]:
        output = run.run(name, [binary, *args], env=run.app_env(name))
        check("UNRESOLVED" not in output, f"{name}: incomplete diagnostic")

    launch_stdout = run.evidence / "launchservices-window.log"
    launch_stderr = run.evidence / "launchservices-stderr.log"
    launch_stdout.write_text("")
    launch_stderr.write_text("")
    run.run("quarantine-isolated", ["/usr/bin/xattr", "-dr", "com.apple.quarantine", app])
    run.run("launchservices", [
        "/usr/bin/open", "-W", "-n", "--stdout", launch_stdout,
        "--stderr", launch_stderr,
        "--env", f"EXD_DATA_DIR={run.root / 'data-launchservices'}",
        app, "--args", "--ui-fixture", "--scene", "home", "--exit-after", "6",
    ])
    launched = launch_stdout.read_text()
    check("window backend=Metal" in launched and "validation_errors=0" in launched,
          "LaunchServices did not finish a valid Metal render")

    results = {}
    for trial, duration in [(1, 29), (2, 3), (3, 3)]:
        name = f"prelogin-{trial}"
        ready = "window_first_present" if trial == 1 else None
        results[name] = run.measure(name, binary, ["--idle-check", "--exit-after", str(duration)], ready)
    results["plugin-history"] = run.measure(
        "plugin-history", binary, ["--plugin-fixture", "--scene", "history", "--exit-after", "32"],
        "plugin_history_ready messages=10000 enabled_plugins=2",
    )
    gpu_error = None
    gpu_attempts = []
    for trial in range(1, 4):
        name = "gpu-bench" if trial == 1 else f"gpu-bench-retry-{trial}"
        try:
            run.run(name, [binary, "--gpu-bench"], env=run.app_env(name))
            gpu_error = None
        except SystemExit as error:
            gpu_error = error
        gpu = (run.evidence / f"{name}.log").read_text()
        gpu_rows = [line for line in gpu.splitlines() if line.startswith("gpu_blur=")]
        gpu_attempts.append({"test": name, "samples": gpu_rows, "passed": gpu_error is None})
        if gpu_error is None:
            check(len(gpu_rows) == 2 and all("validation_errors=0" in row for row in gpu_rows),
                  "GPU benchmark did not produce both blur measurements")
            break
    results["gpu"] = gpu_attempts
    results["media-sampler"] = run.measure("media-bench", binary, ["--media-bench"])
    media = (run.evidence / "media-bench.log").read_text()
    media_result = next((line for line in media.splitlines() if line.startswith("media_bench messages=240 ")), None)
    check(media_result, "media benchmark did not produce a 240-message sample")
    fields = dict(item.split("=", 1) for item in media_result.split()[1:])
    check(fields["video_frames"] == fields["voice_decoded"] == "true", "media playback was incomplete")
    check(fields["active_video"] == "0" and fields["active_audio"] == "false", "media playback remained active")
    check(int(fields["cache_peak_bytes"]) <= int(fields["cache_limit_bytes"]), "media cache exceeded its limit")
    check(float(fields["peak_rss_mib"]) <= 280 and float(fields["background_cpu_pct"]) < 1
          and float(fields["rss_drop_mib"]) > 0, "media resource gate failed")
    results["media"] = media_result
    (run.evidence / "bundle-metrics.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results, indent=2))
    if gpu_error:
        raise gpu_error


def main():
    workspace = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, default=workspace / "target/dist/exDesktop-rs.app")
    parser.add_argument("--media-fixtures", type=Path, required=True, help="pre-generated synthetic media")
    parser.add_argument("--out", type=Path, default=workspace / "target/phase6")
    options = parser.parse_args()
    evidence = options.out.resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="exd-phase6-", dir="/private/tmp") as isolated:
        root = Path(isolated)
        run = Verification(root, evidence)
        app = root / "exDesktop-rs.app"
        run.run("copy-app", ["/usr/bin/ditto", options.app.resolve(strict=True), app])
        run.run("copy-media", ["/usr/bin/ditto", options.media_fixtures.resolve(strict=True), root / "media"])
        verify(run, app)


if __name__ == "__main__":
    main()
