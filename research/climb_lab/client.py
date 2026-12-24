"""Climb API client (signed in as you, or as the local dev user against local_server.py)."""

import json
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

from . import auth, config


class ApiError(Exception):
    def __init__(self, status, message):
        super().__init__(f"HTTP {status}: {message}")
        self.status = status


class Client:
    def __init__(self, env):
        self.env = env
        self.base = config.site(env)

    # ------------------------------------------------------------ plumbing
    def _auth_headers(self):
        return {} if self.env == "local" else {"Authorization": f"Bearer {auth.access_token(self.env)}"}

    def request(self, method, path, body=None):
        headers = {"User-Agent": config.USER_AGENT, **self._auth_headers()}
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(self.base + path, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                raw = r.read()
                return json.loads(raw) if raw else None
        except urllib.error.HTTPError as e:
            try:
                msg = json.loads(e.read()).get("error") or e.reason
            except ValueError:
                msg = e.reason
            raise ApiError(e.code, msg) from None
        except urllib.error.URLError as e:
            raise ApiError(0, f"could not reach {self.base}: {e.reason}") from None

    def _absolute(self, url):
        return self.base + url if url.startswith("/") else url

    def _fetch(self, url):
        """GET a presigned (or local) URL. Never sends the access token: the link carries its own grant."""
        req = urllib.request.Request(self._absolute(url), headers={"User-Agent": config.USER_AGENT})
        with urllib.request.urlopen(req, timeout=300) as r:
            return r.read()

    # ------------------------------------------------------------ API
    def me(self):
        return self.request("GET", "/api/me")

    def list_climbs(self):
        return self.request("GET", "/api/climbs")

    def get_climb(self, climb_id):
        return self.request("GET", f"/api/climbs/{urllib.parse.quote(climb_id)}")

    def put_labels(self, climb_id, labels):
        return self.request("PUT", f"/api/climbs/{urllib.parse.quote(climb_id)}/labels", labels)

    def reprocess_all(self, only_outdated=True):
        return self.request("POST", "/api/reprocess", {"only_outdated": only_outdated})

    def gpx(self, climb_id):
        """The original GPX bytes."""
        link = self.request("GET", f"/api/climbs/{urllib.parse.quote(climb_id)}/gpx")
        return self._fetch(link["url"])

    def upload(self, path, pack_weight_lb, label=None):
        """Upload one GPX file the way the website does: presigned POST straight to storage."""
        path = Path(path)
        r = self.request("POST", "/api/uploads",
                         {"filename": path.name, "pack_weight_lb": pack_weight_lb, "label": label})
        up = r["upload"]
        data = path.read_bytes()
        if len(data) > up["max_bytes"]:
            self.request("DELETE", f"/api/climbs/{r['climb']['id']}")
            raise ApiError(413, f"{path.name} is larger than {up['max_bytes'] // 1048576} MB")
        boundary = uuid.uuid4().hex
        parts = [f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
                 for k, v in up["fields"].items()]
        parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="upload.gpx"\r\n'
                     "Content-Type: application/gpx+xml\r\n\r\n".encode() + data + b"\r\n")
        parts.append(f"--{boundary}--\r\n".encode())
        req = urllib.request.Request(self._absolute(up["url"]), data=b"".join(parts), method="POST",
                                     headers={"Content-Type": f"multipart/form-data; boundary={boundary}",
                                              "User-Agent": config.USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=300):
                pass
        except urllib.error.HTTPError as e:
            self.request("DELETE", f"/api/climbs/{r['climb']['id']}")
            raise ApiError(e.code, f"upload of {path.name} was rejected") from None
        return r["climb"]
