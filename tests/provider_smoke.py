"""Offline smoke test: compiled Orbit server -> two mock CLIs, no model calls.

Usage: python tests/provider_smoke.py target/debug/orbit-desk[.exe]
Requires Python 3.9+ and rustc. Run without -O. No third-party Python packages.
"""
from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
import html.parser
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request


class TokenParser(html.parser.HTMLParser):
    token = ""

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "meta" and attrs.get("name") == "orbit-token":
            self.token = attrs["content"]


def assert_exited(pid, wine):
    """Test at the first terminal snapshot, without giving a late kill time."""
    assert pid > 0
    if wine:
        # Windows PIDs in Wine don't match host PIDs. Check sentinels below.
        return
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes
        win = ctypes.WinDLL("kernel32", use_last_error=True)
        win.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        win.OpenProcess.restype = wintypes.HANDLE
        win.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        win.WaitForSingleObject.restype = wintypes.DWORD
        win.CloseHandle.argtypes = [wintypes.HANDLE]
        handle = win.OpenProcess(0x00100000, False, pid)  # SYNCHRONIZE only
        if not handle:
            assert ctypes.get_last_error() == 87, ctypes.get_last_error()  # No such PID.
            return
        try:
            assert win.WaitForSingleObject(handle, 0) == 0, f"Still running: {pid}"
        finally:
            win.CloseHandle(handle)
        return
    try:
        os.kill(pid, 0)  # Existence probe only. Does not send a signal.
    except ProcessLookupError:
        return
    raise AssertionError(f"CLI process {pid} still exists after terminal cancellation")


def check_times(record, *, terminal):
    start, update, finish = (record[k] for k in ("started_at", "updated_at", "finished_at"))
    assert isinstance(start, int) and start > 10**12, record
    assert isinstance(update, int) and start <= update, record
    assert (finish == update if terminal else finish is None), record


def run(binary, temp, wine):
    directory = temp / "Project проба"
    directory.mkdir()
    (directory / "marker.txt").write_text("Test project", encoding="utf-8")
    isolated_home = temp / "Home"
    for folder in (".claude", ".agents", ".codex"):
        skill_dir = isolated_home / folder / "skills" / "ui-example"
        skill_dir.mkdir(parents=True)
        (skill_dir / "SKILL.md").write_text("Private skill body", encoding="utf-8")
    tools = temp / "CLI fixtures"
    tools.mkdir()
    suffix = ".exe" if os.name == "nt" or wine else ""
    codex = tools / ("codex" + suffix)
    claude = tools / ("claude" + suffix)
    fixture_src = Path(__file__).parent / "fixtures" / "provider.rs"
    compile_fixture = ["rustc", "--edition=2021", str(fixture_src), "-o", str(codex)]
    if wine:
        compile_fixture += ["--target", "x86_64-pc-windows-gnu"]
        linker = os.environ.get("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER")
        if linker:
            compile_fixture += ["-C", "linker=" + linker]
    subprocess.run(compile_fixture, check=True)
    shutil.copy2(codex, claude)

    def cli_path(path):
        return "Z:" + str(path).replace("/", "\\") if wine else str(path)

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    # Keep provider keys out of fixture processes. Absolute overrides + a
    # private PATH and an empty project prevent accidental use of real CLIs.
    keep = {"SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "TEMP", "TMP", "TMPDIR",
            "LANG", "LC_ALL", "TZ", "PATH", "HOME", "LD_LIBRARY_PATH"}
    env = {k: v for k, v in os.environ.items()
           if k.upper() in keep or (wine and k.startswith("WINE"))}
    env.update(OPENAI_API_KEY="TEST_MARKER_ONLY", ANTHROPIC_API_KEY="TEST_MARKER_ONLY",
               NODE_OPTIONS="NOT_FOR_VERSION_CHECK", ORBIT_CODEX_EXE=cli_path(codex), ORBIT_CLAUDE_EXE=cli_path(claude),
               ORBIT_FIXTURE_DATA=cli_path(temp), CODEX_HOME=cli_path(isolated_home / ".codex"),
               CLAUDE_CONFIG_DIR=cli_path(isolated_home / ".claude"),
               LOCALAPPDATA=cli_path(isolated_home), XDG_CONFIG_HOME=str(isolated_home))
    if not wine:
        env.update(HOME=str(isolated_home), USERPROFILE=str(isolated_home), PATH=str(tools))
    command = [str(binary), "--no-browser", "--port", str(port)]
    if wine:
        command = [wine] + command
    app = subprocess.Popen(command, env=env, cwd=temp, stdout=subprocess.DEVNULL)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    token = ""

    def request(endpoint, payload=None, method=None, status=200):
        headers = {"Origin": origin}
        if token:
            headers["X-Orbit-Token"] = token
        if payload is not None:
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            headers["Content-Type"] = "application/json"
        else:
            data = None
        req = urllib.request.Request(origin + endpoint, data=data, headers=headers, method=method)
        try:
            response = opener.open(req, timeout=8)
        except urllib.error.HTTPError as ex:
            response = ex
        with response:
            value = response.read().decode("utf-8")
            assert response.status == status, (endpoint, response.status, value)
            return json.loads(value) if endpoint.startswith("/api") else value

    def wait_for(probe, timeout=15):
        until = time.monotonic() + timeout
        while time.monotonic() < until:
            value = probe()
            if value:
                return value
            time.sleep(.04)
        raise TimeoutError("Expected fixture condition did not occur.")

    def page():
        if app.poll() is not None:
            raise RuntimeError(f"Orbit exited: {app.returncode}")
        try:
            return request("/")
        except (urllib.error.URLError, ConnectionError):
            return False

    def terminal(run_path):
        value = request(run_path)
        return value if value["status"] in {"completed", "failed", "cancelled"} else None

    try:
        parser = TokenParser()
        parser.feed(wait_for(page, timeout=40))
        request("/api/preflight", {}, status=403)
        request("/api/providers", status=403)
        request("/api/cli/check", {}, status=403)
        request("/api/history", status=403)
        token = parser.token
        assert token and token != "__ORBIT_TOKEN__"
        info = request("/api/providers")
        assert info["version"] == "0.4.0" and info["latest"] is None
        assert info["default_workspace"] == "" and not info["profiles_issue"], info
        assert request("/api/history") == {"runs": []}
        assert not list(tools.glob("version-*")), "CLI launched during discovery"
        check = {"provider": "codex", "workspace": "", "cli_path": cli_path(codex), "source": "environment"}
        request("/api/cli/check", dict(check, provider="demo"), status=400)
        request("/api/cli/check", dict(check, args=["exec"]), status=400)
        request("/api/cli/check", dict(check, source="project"), status=409)
        request("/api/cli/check", dict(check, cli_path=cli_path(claude)), status=409)
        request("/api/cli/check", dict(check, workspace=cli_path(tools)), status=400)
        assert not list(tools.glob("version-*")), "Invalid check launched a CLI"
        for name, path, number in [("codex", codex, "0.123.4"), ("claude", claude, "2.3.456")]:
            result = request("/api/cli/check", dict(check, provider=name, cli_path=cli_path(path)))
            assert result["status"] == "version" and result["version"] == number, result
            assert set(result) == {"status", "version", "elapsed_ms"}
            assert_exited(int((tools / ("version-" + name)).read_text()), wine)
        mode = tools / "version-mode"
        for scenario, expected in (("overflow","overflow"), ("error","exit"), ("unknown","unknown")):
            mode.write_text(scenario)
            result = request("/api/cli/check", check)
            assert result["status"] == expected and result["version"] is None, result
            assert "PRIVATE_VERSION_MARKER" not in repr(result)
        mode.write_text("slow")
        pid_marker = tools / "version-codex"
        pid_marker.unlink()
        with ThreadPoolExecutor(1) as pool:
            future = pool.submit(request, "/api/cli/check", check)
            wait_for(lambda: pid_marker.is_file() and pid_marker.stat().st_size)
            request("/api/cli/check", check, status=409)
            request("/api/runs", dict(provider="demo", prompt="ignored"), status=409)
            assert request("/api/history") == {"runs": []}
            result = future.result(timeout=7)
            assert result["status"] == "timeout" and 2900 <= result["elapsed_ms"] < 6500, result
            assert_exited(int(pid_marker.read_text()), wine)
        mode.unlink()
        print("diagnostics: PASS explicit check, source + path pinning, separate provider versions, no stdin/key, bounded errors and timeout, parallel gate")

        project = {"workspace": cli_path(directory)}
        alt = temp / "Manual CLI"
        alt.mkdir()
        alternate = alt / codex.name
        shutil.copy2(codex, alternate)
        input_for_profile = dict(**project, prompt="CONFIG_CPP_NOT_PERSISTED", provider="codex",
                                 mode="read-only", model="fixture-normal", max_agents=2)
        original = request("/api/preflight", input_for_profile)
        assert original["cli_path"] == cli_path(codex)
        assert request("/api/project", project)["profile"] is None
        profile = dict(**project, provider="codex", model="fixture-normal", max_agents=2,
                       codex_path=cli_path(alternate), claude_path="")
        request("/api/project/save", dict(profile, max_agents=6), status=400)
        request("/api/project/save", dict(profile, mode="write"), status=400)
        request("/api/project/save", dict(profile, codex_path="codex"), status=400)
        request("/api/project/save", dict(profile, codex_path=cli_path(claude)), status=400)
        request("/api/project/save", dict(profile, workspace=cli_path(alt)), status=400)
        saved = request("/api/project/save", profile)
        assert saved["profile"] == profile and saved["mode"] == "read-only", saved
        providers = {x["id"]: x for x in saved["providers"]}
        assert providers["codex"]["source"] == "project" and providers["codex"]["cli_path"] == cli_path(alternate)
        assert providers["claude"]["source"] == "environment" and providers["claude"]["cli_path"] == cli_path(claude)
        assert not (alt / "version-codex").exists()
        manual_check = dict(check, **project, cli_path=cli_path(alternate), source="project")
        request("/api/cli/check", dict(check, **project), status=409)
        assert request("/api/cli/check", manual_check)["version"] == "0.123.4"
        assert (alt / "version-codex").exists()
        other = temp / "Second project"
        other.mkdir()
        assert request("/api/project", {"workspace": cli_path(other)})["profile"] is None
        request("/api/runs", dict(input_for_profile, preflight=original), status=409)
        assert request("/api/preflight", input_for_profile)["cli_path"] == cli_path(alternate)
        backup = alt / ("renamed-" + alternate.name)
        alternate.rename(backup)
        assert not request("/api/project", project)["providers"][1]["available"], "Broken manual path must not silently fall back"
        request("/api/preflight", input_for_profile, status=400)
        request("/api/cli/check", manual_check, status=400)
        backup.rename(alternate)
        data_on_disk = (isolated_home / "OrbitDesk" / "profiles-v1.json").read_text(encoding="utf-8")
        assert "CONFIG_CPP_NOT_PERSISTED" not in data_on_disk
        assert json.loads(data_on_disk)["list"] == [profile]
        request("/api/quit", method="POST")
        assert app.wait(timeout=10) == 0
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        origin = f"http://127.0.0.1:{port}"
        command[-1] = str(port)
        app = subprocess.Popen(command, env=env, cwd=temp, stdout=subprocess.DEVNULL)
        parser = TokenParser()
        parser.feed(wait_for(page, timeout=40))
        token = parser.token
        info = request("/api/providers")
        assert info["default_workspace"] == cli_path(directory), info
        assert request("/api/project", project)["profile"] == profile
        assert request("/api/project/forget", project)["profile"] is None
        assert request("/api/preflight", input_for_profile)["cli_path"] == cli_path(codex)
        assert request("/api/providers")["default_workspace"] == ""
        print("profiles: PASS project isolation, local persistence across restart from auto-port, exact CLI precedence, stale preflight, missing CLI fails closed, forget")
        assert "Private skill body" not in repr(info)
        options = {p["id"]: p for p in info["providers"]}
        for provider in ("codex", "claude"):
            assert options[provider]["available"], options
            if not wine or provider == "claude":
                assert options[provider]["skills"] == ["ui-example"], options
            payload = dict(prompt="INPUT_SENTINEL Живое стекло & | $ /", provider=provider,
                           model="fixture-normal", workspace=cli_path(tools / ".." / directory.name),
                           mode="read-only", max_agents=2)
            request("/api/runs", dict(payload, model="--tools"), status=400)
            for bad in [dict(mode="write"), dict(workspace=cli_path(tools)),
                        dict(workspace="relative"), dict(workspace="//server/share"),
                        dict(workspace=cli_path(directory / "marker.txt")),
                        dict(prompt="sk-" + "x" * 40), dict(max_agents=8)]:
                request("/api/preflight", dict(payload, **bad), status=400)
            pre = request("/api/preflight", payload)
            assert pre["workspace"] == cli_path(directory), pre
            assert pre["cli_path"] == cli_path(tools / (provider + suffix)), pre
            assert pre["skills"] == ["ui-example"], pre
            for change in (dict(cli_path="other"), dict(workspace="other"), dict(skills=[])):
                request("/api/runs", dict(payload, preflight=dict(pre, **change)), status=409)
            request("/api/runs", payload, status=409)
            assert not list(temp.glob(provider + "-*-invoked")), "Preflight invoked a CLI"

            def start(model):
                run = request("/api/runs", dict(payload, model=model, preflight=pre), status=202)
                assert run["status"] == run["phase"] == "queued", run
                assert run["started_at"] is run["finished_at"] is None
                assert run["workspace"] == pre["workspace"] and run["max_agents"] == 2, run
                return "/api/runs/" + run["id"]

            path = start("fixture-normal")
            result = wait_for(lambda: terminal(path))
            assert result["status"] == "completed", result
            check_times(result, terminal=True)
            assert result["summary"] == "Итог: оба ответа получены.", result
            assert [task["output"] for task in result["tasks"]] == ["UI_OK", "TESTS_OK"], result
            assert [task["brief"] for task in result["tasks"]] == ["Scan UI", "Scan tests"]
            for task in result["tasks"]:
                check_times(task, terminal=True)
                assert task["status"] == task["phase"] == "completed"
                assert result["started_at"] <= task["started_at"] <= task["finished_at"] <= result["finished_at"]
            assert request("/api/providers")["latest"] == result
            assert request(path + "/cancel", method="POST") == result
            path = start("fixture-fail")
            error = wait_for(lambda: terminal(path))
            assert error["status"] == "failed", error
            check_times(error, terminal=True)
            assert "PRIVATE_DIAGNOSTIC_MARKER" not in repr(error), error
            assert "вход" in error["summary"], error

            path = start("fixture-secret")
            hidden = wait_for(lambda: terminal(path))
            assert hidden["status"] == "failed" and "x" * 40 not in repr(hidden)
            assert "скрыт" in hidden["summary"] and not hidden["tasks"]

            for model, phase, blocked, completed in (
                ("fixture-stop", "planning", ["planner"], 0),
                ("fixture-both", "workers", ["worker-A", "worker-B"], 0),
                ("fixture-partial", "workers", ["worker-B"], 1),
                ("fixture-synthesis", "synthesis", ["summary"], 2),
            ):
                path = start(model)
                markers = [temp / f"{provider}-{model}-{stage}" for stage in blocked]
                wait_for(lambda: all(p.is_file() and p.stat().st_size for p in markers))
                pids = [int(p.read_text()) for p in markers]

                def active():
                    state = request(path)
                    ready = sum(t["status"] == "completed" for t in state["tasks"])
                    return state if ready == completed and state["phase"] == phase else None

                before = wait_for(active)
                request("/api/cli/check", check, status=409)
                check_times(before, terminal=False)
                for task in before["tasks"][completed:]:
                    assert task["status"] == "running" and task["phase"] == "working"
                    check_times(task, terminal=False)
                assert request(path) == before, "Polling must not move timestamps"
                request("/api/runs", payload, status=409)
                stopping = request(path + "/cancel", method="POST")
                assert stopping["status"] == stopping["phase"] == "stopping", stopping
                check_times(stopping, terminal=False)
                assert stopping["updated_at"] >= before["updated_at"]
                for task in stopping["tasks"][completed:]:
                    assert task["status"] == task["phase"] == "stopping"
                    check_times(task, terminal=False)
                cancelled = wait_for(lambda: terminal(path))
                assert cancelled["status"] == cancelled["phase"] == "cancelled", cancelled
                for pid in pids:
                    assert_exited(pid, wine)
                check_times(cancelled, terminal=True)
                assert cancelled["finished_at"] >= stopping["updated_at"]
                assert cancelled["tasks"][:completed] == before["tasks"][:completed]
                for task in cancelled["tasks"][completed:]:
                    assert task["status"] == task["phase"] == "cancelled"
                    check_times(task, terminal=True)
                assert request(path + "/cancel", method="POST") == cancelled
            assert sorted(p.name for p in directory.iterdir()) == ["marker.txt"]
            assert (directory / "marker.txt").read_text() == "Test project"
            print(provider + ": PASS preflight, stdin, parallelism, synthesis, timestamps, "
                  "redaction, stop during planning/workers/partial/synthesis")

        history = request("/api/history")["runs"]
        assert len(history) == 12 and [x["id"] for x in history] == [str(i) for i in range(14, 2, -1)], history
        assert {"failed","completed","cancelled"}.issubset({x["status"] for x in history})
        assert all(not {"workspace","summary","tasks","prompt"}.intersection(x) for x in history)
        assert "PRIVATE_DIAGNOSTIC_MARKER" not in repr(history)
        assert request("/api/runs/8")["status"] == "completed"
        request("/api/runs/2", status=404)
        assert not (tools / "should-not-exist").exists()
        print("history: PASS newest first, 12 entries, no outputs/paths, older report accessible, oldest evicted")
        # Exercise the app-level Quit action too, not just per-run Stop.
        start("fixture-quit")
        markers = [temp / f"{provider}-fixture-quit-worker-{letter}" for letter in "AB"]
        wait_for(lambda: all(p.is_file() and p.stat().st_size for p in markers))
        pids = [int(p.read_text()) for p in markers]
        request("/api/quit", method="POST")
        assert app.wait(timeout=10) == 0
        for pid in pids:
            assert_exited(pid, wine)
        if wine:
            time.sleep(8.5)  # Wine PIDs can't be checked from the host.
        assert not list(temp.glob("*-should-not-exist")), "CLI outlived cancellation"
        print("quit: PASS shutdown with two active CLI processes")
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=10)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run this test without Python's -O flag.")
    arguments = ArgumentParser()
    arguments.add_argument("binary", type=Path)
    arguments.add_argument("--wine", help="Optional Wine launcher for a cross-compiled x64 Windows build")
    cli = arguments.parse_args()
    with tempfile.TemporaryDirectory(prefix="orbit-provider-") as work:
        run(cli.binary.resolve(strict=True), Path(work).resolve(), cli.wine)
