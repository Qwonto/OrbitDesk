"""Optional visual integration tests against a local Orbit process and two
synthetic CLI fixtures. No account, project secrets or internet required.
Usage: python tests/ui_smoke.py target/debug/orbit-desk --chromium PATH
Requirements: Python 3.9+, playwright, local Chromium, rustc.
"""
from argparse import ArgumentParser
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.request

from playwright.sync_api import sync_playwright, expect


def run(binary, chromium, images, root):
    tools = root / "CLI"
    home = root / "Home"
    first = root / "Один"
    second = root / "Два"
    manual = root / "Codex Desktop" / "bin" / "78abd7d9"
    for folder in [tools, first, second, manual, home]:
        folder.mkdir(parents=True)
    for project in [first, second]:
        (project / "marker.txt").write_text("Test project", encoding="utf-8")
    for folder in [".claude", ".agents", ".codex"]:
        skill = home / folder / "skills" / "ui-example"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text("Private skill body", encoding="utf-8")
    ext = ".exe" if os.name == "nt" else ""
    codex = tools / ("codex" + ext)
    claude = tools / ("claude" + ext)
    alternate = manual / codex.name
    fixture = Path(__file__).parent / "fixtures" / "provider.rs"
    subprocess.run(["rustc", "--edition=2021", str(fixture), "-o", str(codex)], check=True)
    shutil.copy2(codex, claude)
    shutil.copy2(codex, alternate)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    env = {k: v for k, v in os.environ.items()
           if k.upper() in {"SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "TEMP", "TMP", "TMPDIR",
                            "LANG", "LC_ALL", "TZ", "LD_LIBRARY_PATH"}}
    env.update(HOME=str(home), USERPROFILE=str(home), PATH=str(tools), CODEX_HOME=str(home / ".codex"),
               LOCALAPPDATA=str(home), XDG_CONFIG_HOME=str(home), CLAUDE_CONFIG_DIR=str(home / ".claude"),
               ORBIT_FIXTURE_DATA=str(root), ORBIT_FIXTURE_UI="yes", APPDATA=str(home))
    proc = subprocess.Popen([str(binary), "--no-browser", "--port", str(port)],
                            cwd=root, env=env, stdout=subprocess.DEVNULL)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        until = time.monotonic() + 10
        while True:
            try:
                with opener.open(origin, timeout=1):
                    break
            except OSError:
                if proc.poll() is not None or time.monotonic() >= until:
                    raise
                time.sleep(.05)
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=str(chromium) if chromium else None, headless=True)
            ctx = browser.new_context(viewport={"width": 1300, "height": 850}, locale="ru-RU")
            errors = []
            posts = []
            def restrict(route):
                req = route.request
                if req.url.startswith(origin + "/"):
                    if req.method == "POST":
                        posts.append(req.url[len(origin):])
                    route.continue_()
                else:
                    errors.append("Unexpected request " + req.url)
                    route.abort()
            ctx.route("**/*", restrict)
            page = ctx.new_page()
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.set_default_timeout(7000)
            loc = page.locator
            click = page.click
            def shot(name):
                if images:
                    images.mkdir(exist_ok=True, parents=True)
                    page.screenshot(path=str(images / (name + ".png")), animations="disabled")
            def width(w, h):
                page.set_viewport_size({"width": w, "height": h})
                page.wait_for_function("() => !!document.body")
                bad = page.evaluate("""() => ['html','#dialogContent','#dialog'].filter(s=>{
                    const e=document.querySelector(s); return e && e.clientWidth &&
                        e.scrollWidth > e.clientWidth+1;
                })""")
                if bad:
                    overflow = page.evaluate("""() => [...document.querySelectorAll('body *')].filter(e=>
                      e.getBoundingClientRect().right > document.documentElement.clientWidth + 1 &&
                      e.getBoundingClientRect().width > 0).map(e=>[e.id || e.className || e.tagName,
                        e.getBoundingClientRect().right]).slice(-15)""")
                    raise AssertionError((w, h, bad, overflow))
            def workspace(path):
                click("#workspace")
                page.fill("#workspacePath", str(path))
                click("#dialog button[type=submit]")
                expect(loc("#dialog")).not_to_be_visible()
            def model(value):
                click("#model")
                page.fill("#modelId",value)
                click("#dialog button[type=submit]")
            def form(value):
                page.fill("#prompt",value)
                click("#start")
                expect(loc("#confirmStart")).to_be_enabled()
                assert not loc("#confirmStart").evaluate("(e)=>e===document.activeElement")
            def finish():
                expect(loc("#reset")).to_be_visible(timeout=12000)
            try:
                page.goto(origin)
                expect(loc("#buildVersion")).to_have_text("0.4.0")
                expect(loc("#connectionsCount")).to_have_text("2/2")
                expect(loc("#start")).to_be_enabled()
                assert not posts
                assert not list(tools.glob("version-*"))
                width(320,530)
                width(375,660)
                width(720,550)
                width(1300,850)
                shot("compose")
                click("#connections")
                expect(loc("#select-codex")).to_contain_text("PATH")
                expect(loc("#probeState-codex")).to_have_text("Файл найден")
                click("#probe-codex")
                expect(loc("#probeState-codex")).to_contain_text("Версия 0.123.4")
                click("#probe-claude")
                expect(loc("#probeState-claude")).to_contain_text("Версия 2.3.456")
                assert posts == ["/api/cli/check"] * 2
                shot("connections-mock")
                width(380,700)
                shot("connections-380")
                width(320,530)
                width(1300,850)
                (tools / "version-mode").write_text("error")
                click("#probe-codex")
                expect(loc("#probeState-codex")).to_contain_text("ошибкой")
                expect(loc("#dialog")).not_to_contain_text("PRIVATE_VERSION")
                (tools / "version-mode").unlink()
                click("#refreshProviders")
                expect(loc("#probeState-codex")).to_have_text("Файл найден")
                click("#select-codex")
                workspace(first)
                click("#projectProfile")
                page.select_option("#profileProvider","codex")
                page.fill("#profileModel","fixture-normal")
                page.select_option("#profileAgents","2")
                page.fill("#profileCliCodex",str(alternate))
                click("#saveProjectProfile")
                expect(loc(".profile-cli-state").first).to_contain_text("Ручной путь")
                click("#dismiss")
                click("#connections")
                expect(loc("#select-codex")).to_contain_text(str(alternate))
                click("#probe-codex")
                expect(loc("#probeState-codex")).to_contain_text("Версия 0.123.4")
                assert (manual / "version-codex").is_file()
                click("#dismiss")
                first_request = "Проверь макет Orbit Desk на узком экране."
                form(first_request)
                expect(loc(".scope")).to_contain_text("Версия 0.123.4")
                assert "/api/runs" not in posts
                click("#confirmStart")
                finish()
                expect(loc("#summary")).to_contain_text("Итог: оба ответа получены.")
                expect(loc("#tasks .task")).to_have_count(2)
                width(320,530)
                width(375,660)
                width(1300,850)
                click("#tasks .task:first-child summary")
                expect(loc("#tasks .task:first-child .output")).to_contain_text("UI_OK")
                click("#reset")
                workspace(second)
                click("#connections")
                click("#select-claude")
                model("fixture-fail")
                form("Разбери ошибку подключения CLI к Orbit Desk.")
                click("#confirmStart")
                finish()
                expect(loc("#summary")).to_contain_text("вход")
                click("#reset")
                model("fixture-stop")
                form("Оцени план выпуска Orbit Desk для Windows.")
                click("#confirmStart")
                expect(loc("#cancel")).to_be_enabled()
                click("#cancel")
                finish()
                expect(loc("#heading")).to_contain_text("остановлен")
                click("#reset")
                page.fill("#prompt", "Мой черновик")
                click("#recent")
                expect(loc(".journal-entry")).to_have_count(3)
                shot("history-mock")
                page.select_option("#journalStatus","failed")
                expect(loc(".journal-entry")).to_have_count(1)
                expect(loc(".journal-entry")).to_contain_text("Разбери ошибку")
                page.select_option("#journalStatus","")
                page.fill("#journalSearch", "прОверь")
                expect(loc(".journal-entry")).to_have_count(1)
                width(320,530)
                width(375,660)
                width(620,520)
                width(720,580)
                width(1300,850)
                click(".journal-entry")
                expect(loc("#summary")).to_contain_text("Итог")
                click("#reset")
                expect(loc("#prompt")).to_have_value("Мой черновик")
                expect(loc("#pathLabel")).to_have_text(str(second))
                click("#recent")
                click(".journal-entry[data-id='1']")
                click("#edit")
                expect(loc("#dialogTitle")).to_have_text("Заменить черновик?")
                click("#dialog .primary")
                expect(loc("#prompt")).to_have_value(first_request)
                expect(loc("#pathLabel")).to_have_text(str(first))
                expect(loc("#providerName")).to_have_text("Codex CLI")
                expect(loc("#modelName")).to_have_text("fixture-normal")
                assert posts.count("/api/runs") == 3, posts
                click("#connections")
                expect(loc("#select-codex")).to_contain_text(str(alternate))
                expect(loc("#probeState-codex")).to_have_text("Файл найден")
                click("#dismiss")
                page.reload()
                expect(loc("#providerName")).to_have_text("Codex CLI")
                click("#recent")
                expect(loc(".journal-entry")).to_have_count(3)
                assert posts.count("/api/runs") == 3
                assert not errors, errors
                print("GUI PASS: provider lookup, both CLI checks, safe errors + refresh, manual profile, explicit confirmation, run detail and cancel, history/filter, draft, cross-project restore, 320/380/1300 layouts, no external requests")
            except Exception:
                shot("failure")
                print("PAGE ERRORS", errors)
                print("UI TAIL", page.locator("body").inner_text()[-950:])
                raise
            finally:
                browser.close()
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O")
    args = ArgumentParser()
    args.add_argument("binary", type=Path)
    args.add_argument("--chromium", type=Path)
    args.add_argument("--images", type=Path)
    cli = args.parse_args()
    with tempfile.TemporaryDirectory(prefix="desk-test-") as work:
        run(cli.binary.resolve(strict=True), cli.chromium.resolve(strict=True) if cli.chromium else None,
            cli.images, Path(work).resolve())
