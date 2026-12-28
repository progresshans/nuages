"""Loopback browser, standalone application CLI and process controls."""
from contextlib import contextmanager
import json
import re
import secrets
import selectors
import signal
import subprocess
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import (
    HTTPCookieProcessor, HTTPRedirectHandler, ProxyHandler, Request, build_opener,
)


TICKETS = "/api/repairs/"
SUMMARY = "/api/repair-summary/"
ASSETS = "/api/repair-assets/"
DOWNLOAD = "/admin/repair-assets/pages/queue/"
VISITS = "/api/repair-visits/"
SCHEDULE = "/api/repair-schedule/"
CALENDAR = "/admin/repair-visits/pages/schedule/"
COSTS = "/api/repair-costs/"
COST_DESK = "/admin/repair-costs/"
COST_EXPORT = COST_DESK + "pages/estimates/"
LOG = "/api/requests-log/"
NOTES = "/api/notes/"
PASSWORDS = {name: secrets.token_urlsafe(24)
             for name in ("author", "peer", "operator", "observer")}


def command(store, binary, *args, failure=None):
    result = subprocess.run([binary, *args], cwd=store.home, env=store.env, timeout=45,
                            capture_output=True, text=True, stdin=subprocess.DEVNULL)
    if store.account:
        assert store.account[0] not in result.stdout + result.stderr
        assert store.account[2] not in result.stdout + result.stderr
    if failure is not None:
        assert result.returncode > 0 and re.search(failure, result.stderr, re.I), (
            "expected a specific CLI rejection", args[:2], result.returncode)
    elif result.returncode:
        raise RuntimeError(f"Orchard command failed: {args[:2]} (status {result.returncode})")
    return result.stdout


def check(store, binary, expected=True):
    report = json.loads(command(store, binary, "check", "--database", "--format", "json",
                                failure=None if expected else r".*"))
    assert report["ok"] == expected
    assert report["database"] == ("passed" if expected else "failed")
    if expected:
        plan = json.loads(command(store, binary, "migrations", "constraints", "--verify"))
        assert plan["verified"] and "orchard.Ticket" in plan["models"]
        return plan


@contextmanager
def serve(store, binary, *, expansion=None, workers=False, probes=True):
    args = [binary, "run"]
    if expansion:
        start, tip = expansion
        args.extend(["--expanded-from", str(start), "--through", tip])
    elif not workers:
        args.append("--no-workers")
    with subprocess.Popen(args, cwd=store.home, env=store.env, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, text=True) as proc:
        try:
            with selectors.DefaultSelector() as watch:
                watch.register(proc.stdout, selectors.EVENT_READ)
                if not watch.select(timeout=20):
                    raise TimeoutError("Orchard did not announce a local listener")
                line = proc.stdout.readline().strip()
            address = re.search(r" listening on (http://127\.0\.0\.1:[0-9]+)$", line)
            assert address, "expected a loopback-only Orchard instance"
            base = address.group(1)
            if probes:
                Browser(base).request("/ops/live/", status=204)
                Browser(base).request("/ops/ready/", status=204)
            yield base
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            assert proc.returncode == 0, "server did not shut down normally"


class LocalOnly(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class Browser:
    def __init__(self, base, name=None, signup=False):
        self.base = base
        self.opener = build_opener(ProxyHandler({}), HTTPCookieProcessor(), LocalOnly())
        self.identity = None
        if name is not None:
            anonymous = self.json("/api/session/")
            assert anonymous["user"] is None
            self.csrf = anonymous["csrf"]
            assert isinstance(self.csrf, str) and self.csrf
            fields = {"username": name, "password": PASSWORDS[name]}
            if signup:
                created = self.json("/api/auth/signup/", {**fields, "password_confirm": PASSWORDS[name]}, 201)
            signed_in = self.json("/api/auth/login/", fields)
            user = signed_in["user"]
            assert user["username"] == name and isinstance(user["id"], str) and user["id"]
            self.identity = {"id": user["id"], "username": name}
            assert user == self.identity and (not signup or created == self.identity)
            assert signed_in["csrf"] != self.csrf
            self.resume(base)
            assert self.csrf == signed_in["csrf"]

    def resume(self, base):
        # The same browser follows a restart of this isolated service. Its
        # cookie jar stays private. Never export or construct cookie values.
        assert self.identity is not None
        assert re.fullmatch(r"http://127[.]0[.]0[.]1:[0-9]+", base)
        self.base = base
        session = self.json("/api/session/")
        assert session["user"] == self.identity
        self.csrf = session["csrf"]
        assert isinstance(self.csrf, str) and self.csrf

    def request(self, path, data=None, status=200, method="POST", form=False):
        req = Request(self.base + path)
        if data is not None:
            headers = {"Origin": self.base}
            if form:
                headers["Content-Type"] = "application/x-www-form-urlencoded"
                encoded = urlencode({**data, "csrf": self.csrf})
            else:
                headers.update({"Content-Type": "application/json", "X-CSRF-Token": self.csrf})
                encoded = json.dumps(data)
            req = Request(self.base + path, encoded.encode(), headers, method=method)
        try:
            reply = self.opener.open(req, timeout=15)
        except HTTPError as error:
            reply = error
        with reply:
            assert reply.status == status, (req.get_method(), path, reply.status, status)
            self.disposition = reply.headers.get("Content-Disposition", "")
            self.request_id = reply.headers.get("X-Request-Id")
            assert self.request_id
            return reply.read().decode()

    def json(self, *args, **kwargs):
        return json.loads(self.request(*args, **kwargs))


def path(number):
    return TICKETS + str(number) + "/"


def repair(subject):
    return {"subject": subject, "location": "Room 4", "details": "Please inspect."}
