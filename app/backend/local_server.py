#!/usr/bin/env python3
"""
Local dev server for the climb app API. No AWS needed.

- /api/*          the same router the Lambda uses, signed in as a dev user
- /local-upload   stands in for the S3 presigned POST and triggers processing,
                  like the S3 -> EventBridge -> processor path in AWS
- /local-download stands in for the S3 presigned GET of an original GPX file

Run:  app/.venv/bin/python app/backend/local_server.py
Data: app/.localdata/ (delete it to start over)

Binds to 127.0.0.1 only. The dev user is "local-dev-user" and a system
operator (sysop) unless --no-sysop; send an X-Dev-User header to act as
someone else (for testing per-user isolation), who is never a sysop.
On start it re-analyzes climbs from another analyzer build, as a deploy does.
"""

import argparse
import email.parser
import email.policy
import json
import logging
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))

from climb_api.http import dispatch  # noqa: E402
from climb_api.service import MAX_UPLOAD_BYTES, USER_RE, ClimbService, parse_object_key  # noqa: E402
from climb_api.storage_local import LocalStore  # noqa: E402

log = logging.getLogger("local_server")
DEV_USER = "local-dev-user"


def build(data_dir, port):
    store = LocalStore(data_dir, upload_url="/local-upload")

    def reprocess_async(user, ids):
        def run():
            for cid in ids:
                service.process(user, cid)
        threading.Thread(target=run, daemon=True).start()

    def reanalyze_async(only_outdated):   # the re-analysis function's job, in a thread
        threading.Thread(target=service.queue_reanalysis, args=(only_outdated,), daemon=True).start()

    # No weather functions locally: climbs get no conditions estimate, and asking for one answers 503.
    service = ClimbService(store, reprocess_async, system={"environment": "local", "data_dir": str(data_dir)},
                           reanalyze_async=reanalyze_async, weather_jobs=None)
    return store, service


class Handler(BaseHTTPRequestHandler):
    server_version = "climb-local/1"
    service = None
    store = None
    dev_sysop = True

    def log_message(self, fmt, *args):
        log.info("%s %s", self.address_string(), fmt % args)

    def _user(self):
        user = self.headers.get("X-Dev-User") or DEV_USER
        return user if USER_RE.match(user) else None

    def _groups(self):
        """The dev user is a sysop (unless --no-sysop); users picked with X-Dev-User never are."""
        return frozenset({"sysop"}) if self.dev_sysop and self._user() == DEV_USER else frozenset()

    def _send(self, status, payload):
        body = b"" if payload is None else json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Cache-Control", "no-store")
        if payload is not None:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if body:
            self.wfile.write(body)

    def _body(self, limit):
        n = int(self.headers.get("Content-Length") or 0)
        if n > limit:
            return None
        return self.rfile.read(n) if n else b""

    def _api(self, method):
        body = self._body(64 * 1024 + 1)
        if body is None:
            return self._send(413, {"error": "request body too large"})
        status, payload = dispatch(self.service, self._user(), method, self.path.split("?")[0], body, self._groups())
        self._send(status, payload)

    def _upload(self):
        body = self._body(MAX_UPLOAD_BYTES + 64 * 1024)
        if body is None:
            return self._send(413, {"error": "file too large"})
        ctype = self.headers.get("Content-Type", "")
        if not ctype.startswith("multipart/form-data"):
            return self._send(400, {"error": "expected multipart/form-data"})
        msg = email.parser.BytesParser(policy=email.policy.default).parsebytes(
            b"Content-Type: " + ctype.encode("latin-1") + b"\r\n\r\n" + body)
        fields, data = {}, None
        for part in msg.iter_parts():
            name = part.get_param("name", header="content-disposition")
            if name == "file":
                data = part.get_payload(decode=True) or b""
            elif name:
                fields[name] = part.get_content().strip() if part.get_content_maintype() == "text" \
                    else (part.get_payload(decode=True) or b"").decode("utf-8", "replace").strip()
        key = fields.get("key", "")
        parsed = parse_object_key(key)
        # The S3 presigned policy pins the exact key; here, at least require the caller's own prefix.
        if not parsed or parsed[0] != self._user():
            return self._send(403, {"error": "upload key not allowed"})
        if data is None or not 1 <= len(data) <= MAX_UPLOAD_BYTES:
            return self._send(400, {"error": "missing or oversized file"})
        self.store.put_object(key, data, "application/gpx+xml")
        threading.Thread(target=self.service.process, args=parsed, daemon=True).start()
        self._send(204, None)

    def _download(self):
        """Stands in for an S3 presigned GET of the caller's own raw GPX file."""
        key = (parse_qs(urlsplit(self.path).query).get("key") or [""])[0]
        parsed = parse_object_key(key)
        if not parsed or parsed[0] != self._user():
            return self._send(403, {"error": "download key not allowed"})
        try:
            data = self.store.get_object(key)
        except KeyError:
            return self._send(404, {"error": "not found"})
        self.send_response(200)
        self.send_header("Content-Type", "application/gpx+xml")
        self.send_header("Content-Disposition", f'attachment; filename="{parsed[1]}.gpx"')
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.split("?")[0] == "/local-download":
            return self._download()
        if self.path.startswith("/api/"):
            return self._api("GET")
        self._send(404, {"error": "not found"})

    def do_POST(self):
        if self.path.split("?")[0] == "/local-upload":
            return self._upload()
        if self.path.startswith("/api/"):
            return self._api("POST")
        self._send(404, {"error": "not found"})

    def do_PUT(self):
        return self._api("PUT")

    def do_PATCH(self):
        return self._api("PATCH")

    def do_DELETE(self):
        return self._api("DELETE")


def main(argv=None):
    p = argparse.ArgumentParser(description="Local dev API for the climb app")
    p.add_argument("--port", type=int, default=8787)
    p.add_argument("--data", default=str(Path(__file__).resolve().parent.parent / ".localdata"))
    p.add_argument("--no-sysop", action="store_true", help="the dev user is not a system operator")
    args = p.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    store, service = build(args.data, args.port)
    Handler.service, Handler.store, Handler.dev_sysop = service, store, not args.no_sysop
    httpd = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    log.info("climb local API on http://127.0.0.1:%d (data in %s)", args.port, args.data)
    service.reanalyze_async(True)   # like a deploy: climbs from another analyzer build are re-analyzed
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
