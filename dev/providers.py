"""Run the release-only provider tests from the existing workspace build."""

import email.policy
import os
import re
import secrets
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from email.parser import BytesParser
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HOST = "127.0.0.1"
VALKEY = "valkey/valkey:9.2.2-alpine@sha256:63acba13b60aa26caba528dd1db935fc635607daf043cd49f76162187059784c"
RUSTFS = "rustfs/rustfs:1.1.0@sha256:2b7ab5b97481d4670de29826b09999ec809ad94e1825cec39642023477742620"


def run(stage, args, env, *, timeout=120):
    # Even on failure, keep SMTP bodies, job receipts and service details
    # out of the public log. Never pass credentials on the command line.
    try:
        result = subprocess.run(args, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                timeout=timeout, text=True, errors="replace")
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError(f"{stage}: unable to run or timed out") from None
    if result.returncode:
        raise RuntimeError(f"{stage}: exit {result.returncode}")
    return result.stdout


def test(binary, name, env):
    output = run(name, [binary, "--ignored", "--exact", name, "--test-threads=1",
                        "--format=pretty", "--color=never"], env)
    # libtest also succeeds when the selected test no longer exists.
    if (f"test {name} ... ok" not in output.splitlines()
            or "test result: ok. 1 passed; 0 failed; 0 ignored;" not in output):
        raise RuntimeError(f"{name}: expected one passing ignored test")
    print(f"provider test {name} ... ok", flush=True)


class Capture(socketserver.StreamRequestHandler):
    """One envelope per connection. No outbound transport or on-disk spool."""

    def handle(self):
        self.request.settimeout(10)
        self.wfile.write(b"220 capture.example.test ready\r\n")
        for command, reply in [
            (b"EHLO ", b"250 OK"),
            (b"MAIL FROM:<" + self.server.sender + b">", b"250 OK"),
            (b"RCPT TO:<" + self.server.recipient + b">", b"250 OK"),
            (b"DATA\r\n", b"354 send"),
        ]:
            if not self.rfile.readline().startswith(command):
                return
            self.wfile.write(reply + b"\r\n")
        raw = []
        for line in self.rfile:
            if line == b".\r\n":
                message = BytesParser(policy=email.policy.default).parsebytes(b"".join(raw))
                self.server.receipts.append(message)
                self.wfile.write(b"250 accepted\r\n")
                return
            raw.append(line[1:] if line.startswith(b"..") else line)


def capture(binary, name, env, sender, recipient):
    with socketserver.TCPServer((HOST, 0), Capture) as server:
        server.sender = sender + b"@example.test"
        server.recipient = recipient + b"@example.test"
        server.receipts = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            test(binary, name, dict(env, NUAGES_TEST_SMTP_PORT=str(server.server_address[1])))
        finally:
            server.shutdown()
            thread.join()
        return server.receipts


def body(message, kind="plain"):
    part = message.get_body((kind,))
    if part is None:
        raise RuntimeError(f"missing {kind} SMTP part")
    return part.get_content().replace("\r\n", "\n")


def attachments(message):
    return sorted((part.get_filename() or "", part.get_payload(decode=True))
                  for part in message.iter_attachments())


def mail(binaries, env):
    messages = capture(binaries["nuages"], "mail::smtp::tests::isolated_smtp_accepts_multipart_and_account_mail",
                       env, b"sender", b"reader")
    if len(messages) != 2:
        raise RuntimeError("expected two framework SMTP receipts")
    booking, reset = messages
    if (booking["Subject"] != "Booking"
            or "Confirmed\n.Thanks" not in body(booking)
            or "<p>Confirmed</p>" not in body(booking, "html")
            or attachments(booking) != [("ticket.pdf", bytes([0, 255, 128, 13]))]
            or "https://accounts.example.test/recover?token=" not in body(reset)):
        raise RuntimeError("unexpected booking or account mail")
    agenda = capture(binaries["delivery"], "isolated_smtp_confirmation",
                     env, b"agenda", b"confirmation-editor")
    if (len(agenda) != 1 or agenda[0]["Subject"] != "Agenda 예약 확정 안내"
            or not all(value in body(agenda[0]) for value in ("B-17", "2027-01-02", "14:45"))
            or attachments(agenda[0]) != [("arrival.txt", b"Collect your ticket at desk B."),
                                          ("map.txt", b"Use the east entrance.")]):
        raise RuntimeError("unexpected Agenda confirmation or attachments")
    print("provider SMTP: 3 messages verified in memory", flush=True)


@contextmanager
def service(env, port, *args):
    def docker(*command):
        return run(f"docker {command[0]} for {port}", ["docker", "--context", "default", *command], env)

    # Docker allocates the host port atomically. Only remove the container
    # returned by this create, including its disposable anonymous volumes.
    output = docker("create", "--log-driver=none", "-p", f"{HOST}::{port}", *args)
    container = output.strip().rpartition("\n")[2]
    if not re.fullmatch("[0-9a-f]{64}", container):
        raise RuntimeError("missing fixture container ID")
    try:
        docker("start", container)
        address = docker("port", container, f"{port}/tcp").strip()
        match = re.fullmatch(r"127\.0\.0\.1:(\d+)", address)
        if not match:
            raise RuntimeError("expected one loopback port")
        yield int(match[1])
    finally:
        docker("rm", "-fv", container)


def cache(binaries, env):
    with service(env, 6379, VALKEY, "valkey-server", "--save", "", "--appendonly", "no") as port:
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            try:
                with socket.create_connection((HOST, port), timeout=2) as sock:
                    sock.sendall(b"*1\r\n$4\r\nPING\r\n")
                    if sock.makefile("rb").readline() == b"+PONG\r\n":
                        break
            except OSError:
                pass
            time.sleep(0.25)
        else:
            raise RuntimeError("Valkey did not answer PING")
        test(binaries["storage"], "cache::isolated_redis",
             dict(env, NUAGES_TEST_REDIS_URL=f"redis://{HOST}:{port}/"))


def objects(binaries, env):
    key, secret = secrets.token_hex(10), secrets.token_hex(24)
    bucket = "nuages-test-" + secrets.token_hex(8)
    server = dict(env, RUSTFS_ACCESS_KEY=key, RUSTFS_SECRET_KEY=secret)
    with service(server, 9000, "-v", "/data", "-e", "RUSTFS_ACCESS_KEY", "-e", "RUSTFS_SECRET_KEY",
                 "-e", "RUSTFS_CONSOLE_ENABLE=false", RUSTFS, "/data") as port:
        endpoint = f"http://{HOST}:{port}"
        # The runner CLI only provisions this private bucket on the new
        # container. Use neither the runner's account nor a default endpoint.
        client = dict(env, AWS_ACCESS_KEY_ID=key, AWS_SECRET_ACCESS_KEY=secret,
                      AWS_EC2_METADATA_DISABLED="true", AWS_MAX_ATTEMPTS="1",
                      AWS_CONFIG_FILE=os.devnull, AWS_SHARED_CREDENTIALS_FILE=os.devnull)
        aws = ["aws", "--endpoint-url", endpoint, "--region", "us-east-1",
               "--no-cli-pager", "--cli-connect-timeout", "2", "--cli-read-timeout", "4", "s3api"]
        deadline = time.monotonic() + 45
        while True:
            try:
                run("RustFS readiness", [*aws, "list-buckets"], client, timeout=8)
                break
            except RuntimeError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(1)
        run("create private RustFS bucket", [*aws, "create-bucket", "--bucket", bucket], client)
        fixture = dict(env, NUAGES_TEST_S3_ENDPOINT=endpoint, NUAGES_TEST_S3_BUCKET=bucket,
                       NUAGES_TEST_S3_ACCESS_KEY=key, NUAGES_TEST_S3_SECRET_KEY=secret)
        test(binaries["storage"], "attachments::s3_documents", fixture)
        test(binaries["nuages"], "attachments::tests::s3_collision", fixture)


def verify(binaries):
    """Called by the release candidate after one all-features workspace build."""
    if (sys.platform != "linux" or os.getenv("GITHUB_ACTIONS") != "true"
            or os.getenv("GITHUB_EVENT_NAME") != "workflow_dispatch" or os.getenv("SCOPE") != "release"):
        raise RuntimeError("provider tests require a dispatched Linux release candidate")
    if not all(binaries.get(key) for key in ("nuages", "storage", "delivery")):
        raise RuntimeError("missing provider test binaries")
    with tempfile.TemporaryDirectory() as home:
        env = {"HOME": home, "TMPDIR": home, "PATH": os.environ["PATH"], "LANG": "C.UTF-8"}
        mail(binaries, env)
        cache(binaries, env)
        objects(binaries, env)
    print("provider rehearsal: 5 tests passed, fixtures removed", flush=True)
