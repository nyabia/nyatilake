#!/usr/bin/env python3
import argparse
import ipaddress
import json
import os
import secrets
import socket
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory, TemporaryFile
from http.client import HTTPConnection, HTTPSConnection
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import build_opener, ProxyHandler, Request


def loopback_origin(value):
    try:
        url = urlsplit(value)
        local = url.hostname == "localhost" or ipaddress.ip_address(url.hostname).is_loopback
        if (local and url.scheme in {"http", "https"} and not url.username and not url.password
                and url.path in {"", "/"} and not url.query and not url.fragment):
            return value.rstrip("/")
    except ValueError:
        pass
    raise argparse.ArgumentTypeError("포함할 수 있는 주소는 루프백 HTTP(S) origin입니다.")


def webdriver(port):
    opener = build_opener(ProxyHandler({}))

    def call(path, data=None, method=None, timeout=35):
        payload = None if data is None else json.dumps(data).encode()
        req = Request(f"http://127.0.0.1:{port}{path}", method=method, data=payload,
                      headers={"Content-Type": "application/json"})
        try:
            with opener.open(req, timeout=timeout) as res:
                return json.load(res)["value"]
        except HTTPError as exc:
            code = json.load(exc).get("value", {}).get("error", "webdriver error")
            raise RuntimeError(f"{path.rsplit('/', 1)[-1]}: {code}") from None

    return call


READINESS = r"""
const entries = performance.getEntriesByType('resource').filter(e => e.responseEnd > 0);
const ok = e => e.responseStatus >= 200 && e.responseStatus < 400;
const has = check => entries.some(e => ok(e) && new URL(e.name).origin === location.origin &&
                                      check(new URL(e.name).pathname));
const missing = [];
if (location.href !== new URL(arguments[0]).href) missing.push('route');
if (document.documentElement.lang !== 'ko') missing.push('한국어 문서 언어');
if (!document.querySelector('a[data-dioxus-id]')) missing.push('라우터 이벤트 연결');
if (!has(p => /\/nyatilake_bg(?:[-.]|$).*wasm$/.test(p))) missing.push('main WASM');
if (location.pathname === '/') {
    const image = document.querySelector('.landing-landscape');
    if (!image?.complete || !image.naturalWidth) missing.push('서버 소개 이미지');
    if (!document.querySelector('.landing-main .public-preview :is(.preview-notes, .preview-empty)'))
        missing.push('공개 홈 최신 글');
    if (document.querySelector('#app-sidebar, .admin-content, .settings-screen'))
        missing.push('서버 소개에 비공개 화면이 표시됨');
}
if (document.querySelector('.public-layout')) {
    const paths = entries.map(e => new URL(e.name).pathname).concat(
        [...document.querySelectorAll('link[rel="preload"][href],link[rel="prefetch"][href]')]
            .map(l => new URL(l.href).pathname));
    if (paths.some(p => /_render_(app|admin)[^/]*\.wasm$/.test(p)))
        missing.push('공개 화면에서 앱·관리 WASM을 미리 불러왔습니다');
}
const modules = [...document.querySelectorAll('script[type="module"][src]')];
if (!modules.length || modules.some(s => !has(p => p === new URL(s.src).pathname)))
    missing.push('module JS');
const sheets = [...document.querySelectorAll('link[rel~="stylesheet"]')];
if (!sheets.length || sheets.some(l => !l.sheet || !has(p => p === new URL(l.href).pathname)))
    missing.push('CSS');
return missing;
"""


def check_route(call, session, url, timeout, expected_url=None):
    call(session + "/url", {"url": url})
    deadline = time.monotonic() + timeout
    while True:
        missing = call(session + "/execute/sync", {"script": READINESS, "args": [expected_url or url]})
        if not missing or time.monotonic() >= deadline:
            return missing
        time.sleep(.2)


def check_private_http(origin, timeout):
    url = urlsplit(origin)
    connect = HTTPSConnection if url.scheme == "https" else HTTPConnection
    connection = connect(url.hostname, url.port, timeout=timeout)
    try:
        # A well-formed token with no matching session must not bypass the guard.
        connection.request("GET", "/app", headers={
            "Accept": "text/html",
            "Cookie": f"nyatilake_session={secrets.token_hex(32)}",
        })
        with connection.getresponse() as response:
            missing = []
            if response.status != 307 or response.getheader("Location") != "/":
                missing.append("유효하지 않은 세션의 HTTP 307 → /")
            cache = response.getheader("Cache-Control", "")
            if "no-store" not in {directive.strip().lower() for directive in cache.split(",")}:
                missing.append("비공개 응답 Cache-Control: no-store")
            return missing
    finally:
        connection.close()


def check_guest_app_launch(call, session, origin, timeout):
    manifest_start = """
        const done = arguments[0];
        const link = document.querySelector('link[rel="manifest"]');
        if (!link || new URL(link.href).origin !== location.origin) { done(null); return; }
        fetch(link.href, {mode: 'same-origin'}).then(async response => {
            if (!response.ok) return null;
            const manifest = await response.json();
            if (typeof manifest.start_url !== 'string' || !manifest.start_url) return null;
            const start = new URL(manifest.start_url, response.url);
            return start.origin === location.origin ? start.href : null;
        }).then(done, () => done(null));
    """
    start = call(session + "/execute/async", {"script": manifest_start, "args": []})
    if not start or not start.startswith(origin + "/"):
        return ["같은 서버의 PWA 시작 주소"]
    return check_route(call, session, start, timeout, expected_url=origin + "/")


TRANSITION = """
const [frameSelector, linkScope, destination, readySelector, limit, done] = arguments;
const frame = document.querySelector(frameSelector);
const link = document.querySelector(linkScope)?.querySelector('a[href="' + destination + '"]');
if (!frame || !link) { done(['이동 링크 또는 공통 탐색 영역']); return; }
const deadline = performance.now() + limit;
link.click();
function inspect() {
    if (document.querySelector(frameSelector) !== frame || !frame.isConnected) {
        done(['공통 탐색 영역이 교체됨']);
    } else if (location.pathname === destination && document.querySelector(readySelector)) {
        done([]);
    } else if (performance.now() >= deadline) {
        done(['다음 화면 초기화']);
    } else {
        requestAnimationFrame(inspect);
    }
}
requestAnimationFrame(inspect);
"""


def check_transition(call, session, route, timeout):
    target = {
        "/login": (".public-header", ".public-header", "/", ".landing-hero"),
        "/": (".public-header", ".landing-hero", "/login", ".login-card"),
    }.get(route)
    if not target:
        return []
    missing = call(session + "/execute/async", {"script": TRANSITION, "args": [*target, timeout * 1000]})
    return [f"{route} → {target[2]} {item}" for item in missing]


def check_profile_boundaries(call, session, origin, timeout):
    missing = check_route(call, session, origin + "/", timeout)
    if missing:
        return "실패", missing
    target = call(session + "/execute/sync", {"script": """
        return document.querySelector('.landing-main .preview-notes .avatar-link')?.pathname;
    """, "args": []})
    if not target:
        return "미검증 · 공개 홈에 작성자 없음", []
    if not target.startswith("/users/"):
        return "실패", ["공개 작성자 링크"]
    missing = check_route(call, session, origin + target, timeout)
    if not call(session + "/execute/sync", {"script":
            "return !!document.querySelector('.public-layout .profile-details');", "args": []}):
        missing.append("공개 프로필 본문")
    app = origin + "/app/profile/" + target.removeprefix("/users/")
    missing.extend(check_route(call, session, app, timeout, expected_url=origin + "/"))
    return "실패" if missing else "통과", missing


def check_thread_navigation(call, session, origin, timeout):
    reply = call(session + "/execute/async", {"script": """
        const done = arguments[0];
        fetch('/api/public-preview', {mode: 'same-origin'}).then(async response => {
            if (!response.ok) throw new Error('public preview');
            const page = await response.json();
            const note = page.items.map(note => note.pure_renote ? note.renote_target : note)
                .find(note => note?.reply_to && note.reply_parent && note.public_id);
            const path = id => '/notes/' + encodeURIComponent(id);
            if (!note) return [];
            if (note.reply_parent?.id !== note.reply_to) throw new Error('parent projection');
            return [path(note.public_id), path(note.reply_parent.public_id), note.reply_parent.id];
        }).then(done, () => done(null));
    """, "args": []})
    if reply is None:
        return "실패", ["공개 최신 글 API"]
    if not reply:
        return "미검증 · 최근 공개 글에 원문을 볼 수 있는 답글 없음", []
    child, parent, parent_id = reply
    missing = check_route(call, session, origin + child, timeout)
    if missing:
        return "실패", missing
    target = call(session + "/execute/sync", {"script": """
        const cardSelector = '.thread-content > .note-card[data-note-id="' + CSS.escape(arguments[1]) + '"]';
        const card = document.querySelector(cardSelector);
        const link = card?.querySelector('a.note-time');
        if (link?.pathname !== arguments[0] || !link.querySelector('time[datetime]')) return null;
        return [
            cardSelector,
            '.thread-note .note-card[data-note-id="' + CSS.escape(arguments[1]) + '"]',
        ];
    """, "args": [parent, parent_id]})
    if not target:
        return "실패", ["답글 원문 링크 또는 게시 시각"]
    missing = call(session + "/execute/async", {"script": TRANSITION, "args": [
        ".public-layout", target[0], parent, target[1], timeout * 1000]})
    return "실패" if missing else "통과", missing


def check_invitation(call, session, origin, token, timeout):
    opener = build_opener(ProxyHandler({}))
    with opener.open(origin + "/api/site", timeout=timeout) as response:
        site = json.load(response)
    if site["initial_setup"] or site["registration_open"]:
        return ["초기 설정을 완료하고 공개 가입을 닫아야 합니다"]

    missing = []
    for fragment, available in ((token, True), ("invalid-invite", False)):
        # Start a new document instead of navigating between fragment entries.
        call(session + "/url", {"url": origin + "/login"})
        call(session + "/url", {"url": origin + "/signup#" + fragment})
        deadline = time.monotonic() + timeout
        while True:
            evidence = call(session + "/execute/sync", {"script": """
                const requests = performance.getEntriesByType('resource')
                    .map(entry => new URL(entry.name))
                    .filter(url => url.origin === location.origin);
                const username = document.querySelector('form.login-card #username');
                const refused = document.querySelector('.login-card a[href="/login"]');
                return {
                    fragment: location.pathname === '/signup' && location.search === ''
                        && location.hash === '#' + arguments[0],
                    checked: requests.filter(url => url.pathname === '/api/signup/invitation/check').length,
                    submitted: requests.some(url => ['/api/signup', '/api/signup/invitation'].includes(url.pathname)),
                    expectedView: arguments[1] ? !!username : !username && !!refused
                };
            """, "args": [fragment, available]})
            if (evidence["fragment"] and evidence["checked"] == 1
                    and not evidence["submitted"] and evidence["expectedView"]):
                break
            if time.monotonic() >= deadline:
                missing.append("유효한 초대 링크" if available else "잘못된 초대 링크")
                break
            time.sleep(.1)
    return missing


def check_brotli(call, session, origin, timeout):
    asset = call(session + "/execute/sync", {"script": r"""
        return performance.getEntriesByType('resource')
            .map(entry => new URL(entry.name))
            .find(url => url.origin === location.origin &&
                /\/nyatilake_bg(?:[-.]|$).*wasm$/.test(url.pathname))?.pathname;
    """, "args": []})
    if not asset:
        return ["초기 WASM 주소"]
    opener = build_opener(ProxyHandler({}))
    variants = []
    for encoding in ("br", "identity"):
        req = Request(origin + asset, headers={"Accept-Encoding": encoding}, method="HEAD")
        with opener.open(req, timeout=timeout) as response:
            headers = response.headers
            vary = {value.strip().lower() for field in headers.get_all("Vary", [])
                    for value in field.split(",")}
            variants.append((headers.get("Content-Encoding"), headers.get("Content-Type"),
                             int(headers.get("Content-Length", "0")), vary))
    compressed, original = variants
    if (compressed[0] != "br" or original[0] not in (None, "identity")
            or compressed[1] != "application/wasm" or original[1] != "application/wasm"
            or not 0 < compressed[2] < original[2]
            or any("accept-encoding" not in variant[3] for variant in variants)):
        return ["초기 WASM의 Brotli/identity 응답 또는 Vary"]
    print(f"초기 WASM {original[2]:,} → {compressed[2]:,} bytes", flush=True)
    return []

def stop_driver(driver):
    if driver.poll() is None:
        driver.terminate()
        try:
            driver.wait(timeout=10)
        except subprocess.TimeoutExpired:
            driver.kill()
            driver.wait()


def start_browser(args):
    options = {"args": ["-headless"], "prefs": {
        "network.proxy.type": 1, "network.proxy.http": "127.0.0.1", "network.proxy.http_port": 9,
        "network.proxy.ssl": "127.0.0.1", "network.proxy.ssl_port": 9,
        "network.proxy.no_proxies_on": "localhost,127.0.0.1,::1", "network.trr.mode": 5,
    }}
    if args.firefox:
        options["binary"] = args.firefox
    driver_help = subprocess.check_output(
        [args.geckodriver, "--help"], text=True, encoding="utf-8", errors="replace", timeout=15)
    for attempt in (1, 2):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        call = webdriver(port)
        profile = TemporaryDirectory(prefix="nyatilake-firefox-", dir=Path.home(),
                                     ignore_cleanup_errors=True)
        command = [args.geckodriver, "--host", "127.0.0.1", "--port", str(port), "--log", "info"]
        if "--profile-root" in driver_help:
            command.extend(["--profile-root", profile.name])
        driver = None
        try:
            with TemporaryFile() as log:
                driver = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT)
                try:
                    print(f"Firefox 시작 시도 {attempt}/2: GeckoDriver 준비 대기", flush=True)
                    deadline = time.monotonic() + 15
                    while True:
                        try:
                            if call("/status", timeout=2)["ready"]:
                                break
                        except OSError:
                            pass
                        if driver.poll() is not None or time.monotonic() >= deadline:
                            raise RuntimeError("GeckoDriver 시작 시간 초과")
                        time.sleep(.1)
                    print("Firefox 세션 생성 대기", flush=True)
                    session = "/session/" + call("/session", {"capabilities": {"alwaysMatch": {
                        "moz:firefoxOptions": options, "pageLoadStrategy": "eager",
                        "timeouts": {"pageLoad": args.timeout * 1000,
                                     "script": (args.timeout + 2) * 1000}}}}, timeout=120)["sessionId"]
                    print("Firefox 세션 생성 완료", flush=True)
                    return driver, call, session, profile
                except (OSError, RuntimeError) as err:
                    stop_driver(driver)
                    log.seek(0, os.SEEK_END)
                    log.seek(max(0, log.tell() - 8192))
                    print(log.read().decode("utf-8", errors="replace"), flush=True)
                    print(f"Firefox 시작 실패: {err}", flush=True)
                    if attempt == 2:
                        raise
        except BaseException:
            if driver:
                stop_driver(driver)
            profile.cleanup()
            raise
        profile.cleanup()


def run(args):
    driver, call, session, profile = start_browser(args)
    try:
        failed = False
        private_routes = ("/app", "/app/notifications", "/app/note/guest-check",
                          "/app/profile/guest-check", "/search", "/bookmarks",
                          "/settings", "/settings/account", "/admin",
                          "/admin?section=emojis&tab=remote&q=smile", "/admin/members")
        for route in ("/login", "/", *private_routes):
            try:
                private = route in private_routes
                expected = args.origin + "/" if private else None
                missing = check_route(call, session, args.origin + route, args.timeout, expected_url=expected)
                if route == "/login" and args.require_brotli and not missing:
                    missing = check_brotli(call, session, args.origin, args.timeout)
                if not missing and not private:
                    missing = check_transition(call, session, route, args.timeout)
            except (OSError, RuntimeError, ValueError) as err:
                missing = [str(err)]
            print(f"{route}  " + ("실패 — " + ", ".join(missing) if missing else "통과"), flush=True)
            failed |= bool(missing)
        missing = check_private_http(args.origin, args.timeout)
        print("유효하지 않은 세션의 /app 요청  " + ("실패 — " + ", ".join(missing) if missing else "통과"), flush=True)
        failed |= bool(missing)
        missing = check_guest_app_launch(call, session, args.origin, args.timeout)
        print("비로그인 PWA 시작 → 서버 소개  " + ("실패 — " + ", ".join(missing) if missing else "통과"), flush=True)
        failed |= bool(missing)
        status, missing = check_profile_boundaries(call, session, args.origin, args.timeout)
        print("공개 프로필 · 앱 프로필  " + " ".join([status, *missing]), flush=True)
        failed |= bool(missing)
        status, missing = check_thread_navigation(call, session, args.origin, args.timeout)
        print("공개 답글 → 상위 글  " + " ".join([status, *missing]), flush=True)
        failed |= bool(missing)
        if args.invite_fragment:
            try:
                missing = check_invitation(call, session, args.origin, args.invite_fragment, args.timeout)
            except (OSError, RuntimeError):
                missing = ["브라우저에서 초대 링크를 확인할 수 없습니다"]
            print("공개 가입을 닫은 서버의 초대 링크  " + ("실패 — " + ", ".join(missing) if missing else "통과"), flush=True)
            failed |= bool(missing)
        return int(failed)
    finally:
        try:
            call(session, method="DELETE")
        finally:
            stop_driver(driver)
            profile.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Firefox로 공개·앱 경로의 초기화와 배포 자산을 확인합니다.")
    parser.add_argument("origin", type=loopback_origin, help="예: http://127.0.0.1:8080")
    parser.add_argument("--geckodriver", default="geckodriver", help="geckodriver 실행 파일 경로")
    parser.add_argument("--firefox", help="Firefox 실행 파일 경로")
    parser.add_argument("--timeout", type=int, default=15, metavar="초", help="경로별 대기 시간 (기본 15초)")
    parser.add_argument("--require-brotli", action="store_true", help="초기 WASM Brotli 및 identity 제공 확인")
    args = parser.parse_args()
    if args.timeout < 1:
        parser.error("--timeout은 1초 이상이어야 합니다.")
    args.invite_fragment = os.environ.get("NYATILAKE_TEST_SIGNUP_INVITE", "")
    if args.invite_fragment and (len(args.invite_fragment) != 64 or any(
            char not in "0123456789abcdefABCDEF" for char in args.invite_fragment)):
        parser.error("NYATILAKE_TEST_SIGNUP_INVITE에는 로컬 시험 초대 링크의 프래그먼트만 지정해 주세요.")
    try:
        sys.exit(run(args))
    except (OSError, RuntimeError) as err:
        sys.exit(str(err))
