"""Exercise the CLI and bootstrap against an origin that serves real TLS."""
from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import signal
import threading
from ssl import SSLEOFError
from tls_fixture import REFUSED_ORIGIN, configure_tls

from publish_test import *

PARTS = (("javascript", "bin/bun"), ("browser", "session/web/helper.mjs"))


def normal(handler, content):
    reply(handler, 200, len(content), content)


def without_length(handler, content):
    reply(handler, 200, None, content + b"x")


def reply(handler, status, size, body, **headers):
    handler.send_response(status)
    if size is not None:
        handler.send_header("Content-Length", str(size))
    for name, value in headers.items():
        handler.send_header(name, value)
    handler.end_headers()
    if body:
        try:
            handler.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, SSLEOFError):
            pass  # A refusal can close before the server finishes its body.


class Objects(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append(self.path)
        prefix = "/stream/"
        if not self.path.startswith(prefix):
            reply(self, 404, 0, b"")
            return
        relative = self.path.removeprefix(prefix)
        origin = self.server.origin
        if ".." in relative.split("/") or relative.startswith("/") or not (origin / relative).is_file():
            reply(self, 404, 0, b"")
            return
        content = (origin / relative).read_bytes()
        self.server.responses.append(len(content))
        self.server.overrides.get(relative, self.server.response)(self, content)

    def log_message(self, *args):
        pass


@contextmanager
def hosted(s, tls=True):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Objects)
    server.origin = s.origin
    server.requests, server.responses, server.overrides = [], [], {}
    server.response = normal
    address = f"127.0.0.1:{server.server_port}/stream"
    server.url = f"http://{address}"
    if tls:
        cert = configure_tls(server, s.signer.parent)
        server.url = f"https://{address}"
        # A development build reads the fixture CA by name; a release build trusts it as the platform's.
        s.env["CURL_CA_BUNDLE"] = s.env["SSL_CERT_FILE"] = str(cert)
    s.env["EXACT_TOOLCHAIN_ORIGIN"] = server.url
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02})
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def bootstrap(s, url, *args):
    return command(BINS / "exact-bootstrap", s.app, url, s.cache, "--", *args, env=s.env)


class HttpsOrigin(unittest.TestCase):
    def test_embedded_client_ignores_path_curl_and_empty_path(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST,))
            passed(s.publish(FIRST))
            sentinel = Path(folder) / "curl-invoked"
            downloader = Path(folder) / "curl"
            downloader.write_text(f"#!{sys.executable}\nfrom pathlib import Path\nPath({str(sentinel)!r}).write_text('bad')\n")
            downloader.chmod(0o700)
            with hosted(s) as server:
                s.env["PATH"] = folder + os.pathsep + s.env["PATH"]
                passed(s.update("--check"))
                assert server.requests == ["/stream/head.json"]
                assert not sentinel.exists(), "embedded HTTP/TLS client invoked external curl from PATH"
                s.env["PATH"] = ""
                passed(s.update("--check"))
                assert server.requests == ["/stream/head.json", "/stream/head.json"]
                # A proxy the environment names is never used: this one refuses every connection.
                for name in ("NO_PROXY", "no_proxy"):
                    s.env.pop(name, None)
                s.env["ALL_PROXY"] = "http://127.0.0.1:9"
                assert s.update("--check").returncode == 0, "the client used a proxy from the environment"
                assert server.requests[-1] == "/stream/head.json"

    def test_silent_and_dripping_tls_leave_the_app_unlocked(self):
        for drip in (False, True):
            with self.subTest(drip=drip), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder, (FIRST,))
                passed(s.publish(FIRST))
                with hosted(s) as server:
                    s.env["EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS"] = "1500"
                    started, release = threading.Event(), threading.Event()

                    def stalled(handler, content):
                        if drip:
                            reply(handler, 200, len(content), content[:1])
                        started.set()
                        if drip and not release.wait(1):
                            try:
                                handler.wfile.write(content[1:2])
                            except OSError:
                                pass
                        release.wait(3)

                    server.response = stalled
                    before = snapshot(s.app), snapshot(s.cache)
                    with ThreadPoolExecutor(max_workers=1) as worker:
                        pending = worker.submit(s.update)
                        try:
                            assert started.wait(1), "the fixture received no request"
                            app = os.open(s.app, os.O_RDONLY)
                            try:
                                fcntl.flock(app, fcntl.LOCK_EX | fcntl.LOCK_NB)
                            except BlockingIOError:
                                self.fail("the updater held the app lock during an origin read")
                            finally:
                                os.close(app)
                            try:
                                result = pending.result(timeout=2.5)
                            except (TimeoutError, FutureTimeout):
                                self.fail("the updater waited for a stuck downloader")
                            refused(result, "toolchain.origin-timeout")
                        finally:
                            release.set()
                    assert len(server.requests) == 1 and before == (snapshot(s.app), snapshot(s.cache))

    def test_https_checks_and_applies_with_shared_verifier(self):
        for names in ((), PARTS[:1], PARTS[1:], PARTS):
            for size in (128, 8192):
                with self.subTest(parts=len(names), bytes=size), tempfile.TemporaryDirectory() as folder:
                    root = Path(folder)
                    s = Slice(root, update_schema())
                    first = s.build(FIRST, size, names)
                    second = s.build(SECOND, size, names)
                    s.qualify(FIRST, True)
                    s.qualify(SECOND, True)
                    passed(s.publish(FIRST))
                    passed(s.publish(SECOND))
                    initial = {"toolchain": f"sha256:{first['hash']}"}
                    write(s.app_file, initial)
                    record = f"commits/{SECOND}.json"
                    blobs = [f"{r['hash']}.tar.gz" for r in (second, *(second["parts"][name] for name in sorted(second["parts"])))]
                    with hosted(s) as server:
                        # Cold bootstrap can fetch its old pin while the stream advertises a newer one.
                        assert "pinned fixture ran" in passed(bootstrap(s, server.url, "run"))
                        assert server.requests == [f"/stream/{first['hash']}.tar.gz"]
                        server.requests.clear()
                        assert "pinned fixture ran" in passed(bootstrap(s, server.url, "run"))
                        assert server.requests == []
                        before = snapshot(s.app), snapshot(s.cache)
                        start = time.monotonic()
                        check = s.update("--check")
                        checked = update_result(check, s.schema)
                        assert checked["status"] == "available" and checked["sequence"] == 2, checked
                        assert server.requests == ["/stream/head.json"], server.requests
                        assert server.responses[-1] <= 512
                        s.reads(check, {"head": [s.head.stat().st_size]})
                        check_kept_pin_and_files(before[0], snapshot(s.app))
                        assert before[1] == snapshot(s.cache)
                        elapsed = (time.monotonic() - start) * 1000
                        print(f"HTTPS check at {size} payload bytes and {len(names)} parts: 1 request, {server.responses[-1]} bytes, {elapsed:.1f} ms")

                        expected = [f"/stream/{p}" for p in ("head.json", record, *blobs)]
                        server.requests.clear()
                        start = time.monotonic()
                        applied = s.update()
                        assert update_result(applied, s.schema)["status"] == "updated"
                        assert server.requests == expected, server.requests
                        s.reads(applied, {"head": [s.head.stat().st_size],
                                          "record": [(s.origin / record).stat().st_size],
                                          "archive": [(s.origin / p).stat().st_size for p in blobs]})
                        elapsed = (time.monotonic() - start) * 1000
                        print(f"HTTPS apply at {size} payload bytes and {len(names)} parts: {len(expected)} requests, {sum(server.responses[-len(expected):])} bytes, {elapsed:.1f} ms")
                        cli_pin, cli_cache = s.app_file.read_bytes(), snapshot(s.cache)
                        write(s.app_file, initial)
                        shutil.rmtree(s.cache)
                        assert "pinned fixture ran" in passed(bootstrap(s, server.url, "run"))
                        server.requests.clear()
                        assert "Updated toolchain" in passed(bootstrap(s, server.url, "update"))
                        assert server.requests == expected, server.requests
                        # Markers include filesystem identities, so compare the archive and
                        # installed files themselves across the two clients.
                        payloads = lambda entries: {name: value for name, value in entries.items()
                                                    if not name.endswith("/.complete.json")}
                        assert cli_pin == s.app_file.read_bytes()
                        assert payloads(cli_cache) == payloads(snapshot(s.cache))

    def test_transport_refusals_leave_cache_unchanged(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder, names=PARTS)
            passed(s.publish(FIRST))
            passed(s.update())
            passed(s.publish(SECOND))
            keep = lambda: (snapshot(s.app), cache_digest(s.cache), snapshot(s.origin))
            before = keep()
            last = f"{packs[SECOND]['parts']['javascript']['hash']}.tar.gz"
            with hosted(s) as server, hosted(s) as other:
                location = REFUSED_ORIGIN + "/stream"
                s.env["EXACT_TOOLCHAIN_ORIGIN"] = location
                s.env.pop("EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS", None)
                refused(s.update(), "toolchain.origin-connection")
                refused(bootstrap(s, location, "update"), "toolchain.origin-connection")
                assert keep() == before
                s.env["EXACT_TOOLCHAIN_ORIGIN"] = server.url
                faults = (
                    ("head.json", lambda h, b: normal(h, b.ljust(513)), "toolchain.head-invalid"),
                    ("head.json", lambda h, b: normal(h, b.replace(SECOND.encode(), FIRST.encode())),
                     "toolchain.head-signature"),
                    (f"commits/{SECOND}.json", lambda h, b: normal(h, b + b"x"), "toolchain.hash-mismatch"),
                    ("head.json", lambda h, b: reply(h, 302, 0, b"", Location=other.url + "/head.json"),
                     "toolchain.origin-redirect"),
                    (last, lambda h, b: reply(h, 200, len(b), b[:-1]), "toolchain.origin-truncated"),
                    (last, lambda h, b: normal(h, b + b"x"), "toolchain.archive-size"),
                    (last, without_length, "toolchain.archive-size"),
                    (last, lambda h, b: normal(h, bytes([b[0] ^ 1]) + b[1:]), "toolchain.hash-mismatch"),
                )
                for path, respond, code in faults:
                    with self.subTest(code=code):
                        server.overrides = {path: respond}
                        for run in (s.update, lambda: bootstrap(s, server.url, "update")):
                            server.requests.clear()
                            result = run()
                            if code == "toolchain.origin-redirect":
                                assert other.requests == [], "the downloader followed a redirect to another origin"
                            refused(result, code)
                            assert server.requests[-1:] == [f"/stream/{path}"] and keep() == before
                # A failed cold launch leaves even an absent cache absent.
                pinned = f"{packs[FIRST]['hash']}.tar.gz"
                server.overrides = {pinned: lambda h, b: normal(h, bytes([b[0] ^ 1]) + b[1:])}
                cold = s.cache.with_name("cold-cache")
                refused(command(BINS / "exact-bootstrap", s.app, server.url, cold, "--", "run", env=s.env),
                        "toolchain.hash-mismatch")
                assert not cold.exists() and keep() == before
                server.overrides = {}
                bad_tls = dict(s.env)
                bad_tls.pop("CURL_CA_BUNDLE")
                bad_tls.pop("SSL_CERT_FILE")
                refused(command(BINS / "exact", "update", "--json", cwd=s.app, env=bad_tls),
                        "toolchain.origin-tls")
                assert keep() == before
                # Embedded HTTP/TLS client works with empty PATH (no external curl dependency).
                no_path = dict(s.env, PATH="")
                assert update_result(
                    command(BINS / "exact", "update", "--json", cwd=s.app, env=no_path),
                    s.schema,
                )["status"] == "updated"

    def test_timeout_is_for_the_whole_read(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            before = snapshot(s.app), snapshot(s.cache)
            with hosted(s) as server:
                s.env["EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS"] = "700"

                def delay(handler, content):
                    time.sleep(0.3)
                    normal(handler, content)

                server.response = delay
                result = s.update()
                assert result.returncode != 0, "each fetch reset the origin deadline"
                refused(result, "toolchain.origin-timeout")
                assert server.requests[:2] == ["/stream/head.json", f"/stream/commits/{FIRST}.json"]
                assert before == (snapshot(s.app), snapshot(s.cache))


    def test_only_development_loopback_can_use_http(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            with hosted(s, tls=False) as server:
                s.env.pop("EXACT_TOOLCHAIN_TEST_LOOPBACK_HTTP", None)
                if COUNTS:
                    assert update_result(s.update("--check"), s.schema)["status"] == "available"
                else:
                    refused(s.update("--check"), "toolchain.origin-invalid")
                    assert server.requests == []
                s.env["EXACT_TOOLCHAIN_TEST_LOOPBACK_HTTP"] = "1"
                if COUNTS:
                    assert update_result(s.update("--check"), s.schema)["status"] == "available"
                else:
                    refused(s.update("--check"), "toolchain.origin-invalid")
                    assert server.requests == []
                s.env["EXACT_TOOLCHAIN_ORIGIN"] = server.url.replace("127.0.0.1", "192.0.2.1")
                refused(s.update("--check"), "toolchain.origin-invalid")
                s.env["EXACT_TOOLCHAIN_ORIGIN"] = ""
                refused(s.update("--check"), "toolchain.offline")

    def ca_bundle_refusals(self, s, root, env):
        """Each bundle refusal names the object and the bundle; a FIFO never outlives the deadline."""
        variable = "SSL_CERT_FILE" if sys.platform == "darwin" else "CURL_CA_BUNDLE"
        bundles = {"empty": (b"", "it holds no PEM certificate"),
                   "invalid": (b"-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----\n",
                               "it holds an invalid PEM certificate"),
                   "large": (b"#" * (4 * 1024 * 1024 + 1), "it is larger than 4194304 bytes")}
        cases = []
        for name, (content, said) in bundles.items():
            (root / f"{name}-ca.pem").write_bytes(content)
            cases.append((name, "30000", "toolchain.origin-tls", said))
        fifo = root / "fifo-ca.pem"
        os.mkfifo(fifo)
        cases += [("fifo", "30000", "toolchain.origin-tls", "it holds no PEM certificate"),
                  ("fifo", "400", "toolchain.origin-timeout", "not read within the fetch deadline")]
        writer = None
        try:
            for name, deadline, code, said in cases:
                if code == "toolchain.origin-timeout":
                    writer = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)  # a writer that never writes
                bundle = root / f"{name}-ca.pem"
                argv = [BINS / "exact", "update", "--check", "--json"]
                start = time.monotonic()
                try:
                    result = subprocess.run(argv, cwd=s.app, capture_output=True, text=True, timeout=5,
                                            env=dict(env, EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS=deadline, **{variable: str(bundle)}))
                except subprocess.TimeoutExpired:
                    raise AssertionError(f"the {name} CA bundle read outlived its deadline")
                elapsed = time.monotonic() - start
                refused(result, code)
                assert f"head.json: CA bundle {bundle}: {said}" in result.stdout, result.stdout
                assert "to a readable PEM file of at most 4194304 bytes, or unset it" in result.stdout, result.stdout
                assert elapsed < 3.0, f"the {name} CA bundle took {elapsed:.2f}s"
        finally:
            if writer is not None:
                os.close(writer)

    def test_ssl_cert_file_and_plaintext_http_behavior(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            with hosted(s) as server:
                ca_only = dict(s.env)
                ca_only.pop("CURL_CA_BUNDLE", None)
                ca_only.pop("EXACT_TOOLCHAIN_CA_BUNDLE", None)
                # The fixture's CA alone: a host SSL_CERT_DIR would add its roots to the control.
                ca_only.pop("SSL_CERT_DIR", None)
                assert ca_only.get("SSL_CERT_FILE")
                assert update_result(
                    command(BINS / "exact", "update", "--check", "--json", cwd=s.app, env=ca_only),
                    s.schema,
                )["status"] == "available"
                assert server.requests == ["/stream/head.json"]
                for bad_value in ("", str(root / "missing-ca.pem")):
                    bad_env = dict(ca_only, SSL_CERT_FILE=bad_value)
                    result = command(BINS / "exact", "update", "--check", "--json", cwd=s.app, env=bad_env)
                    refused(result, "toolchain.origin-tls")
                    if sys.platform == "darwin":
                        assert "head.json: " in result.stdout and "set SSL_CERT_FILE to a readable PEM file" in result.stdout
                    else:
                        assert "head.json: this machine's TLS trust store did not load: " in result.stdout, result.stdout
                        assert ("; point SSL_CERT_FILE at readable PEM certificates, or unset it to use the system store"
                                in result.stdout), result.stdout
                    assert "repair the input or refetch the pinned archive" not in result.stdout, result.stdout
                if sys.platform != "darwin":
                    dir_only = {name: value for name, value in ca_only.items() if name != "SSL_CERT_FILE"}
                    dir_only["SSL_CERT_DIR"] = str(root / "missing-certs")
                    result = command(BINS / "exact", "update", "--check", "--json", cwd=s.app, env=dir_only)
                    refused(result, "toolchain.origin-tls")
                    assert "; point SSL_CERT_DIR at readable PEM certificates, or unset it" in result.stdout, result.stdout
                    # A cold bootstrap fetches the pinned archive itself and prints the same remedy.
                    cold = root / "tls-cold-cache"
                    result = command(BINS / "exact-bootstrap", s.app, server.url, cold, "--", "run",
                                     env=dict(ca_only, SSL_CERT_FILE=""))
                    refused(result, "toolchain.origin-tls")
                    said = result.stdout + result.stderr
                    assert ": this machine's TLS trust store did not load: " in said, said
                    assert "; point SSL_CERT_FILE at readable PEM certificates, or unset it" in said, said
                    assert "repair the input or refetch the pinned archive" not in said, said
                # A Linux release build reads no bundle itself: the platform verifier reads SSL_CERT_FILE.
                if sys.platform == "darwin" or COUNTS:
                    self.ca_bundle_refusals(s, root, ca_only)
            if COUNTS:
                with hosted(s, tls=False) as server:
                    for stale in ("", str(root / "missing-ca.pem")):
                        plain_env = dict(s.env, SSL_CERT_FILE=stale)
                        plain_env.pop("CURL_CA_BUNDLE", None)
                        plain_env.pop("EXACT_TOOLCHAIN_CA_BUNDLE", None)
                        assert update_result(
                            command(BINS / "exact", "update", "--check", "--json", cwd=s.app, env=plain_env),
                            s.schema,
                        )["status"] == "available"
