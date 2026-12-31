"""
Filesystem storage for local development (mirrors storage_aws.AwsStore).

Layout under the data directory:
    objects/<key>                    raw uploads, results and weather-context/ snapshots
    table/<user>/settings.json
    table/<user>/profile.json
    table/<user>/climbs/<id>.json
    handles/<handle>.json            {"user": ...} for each profile address
"""

import json
import threading
from pathlib import Path
from urllib.parse import quote

from .service import HANDLE_RE, USER_RE, HandleTaken, ProfileExists


class LocalStore:
    def __init__(self, root, upload_url):
        self.root = Path(root)
        self.upload_url = upload_url
        self.lock = threading.RLock()
        (self.root / "objects").mkdir(parents=True, exist_ok=True)
        (self.root / "table").mkdir(parents=True, exist_ok=True)

    # ------------------------------------------------------------ helpers
    def _user_dir(self, user):
        if not USER_RE.match(user) or user in (".", ".."):
            raise ValueError("bad user id")
        return self.root / "table" / user

    def _obj(self, key):
        parts = key.split("/")
        if any(p in ("", ".", "..") for p in parts):
            raise ValueError("bad key")
        return self.root / "objects" / Path(*parts)

    @staticmethod
    def _read(path):
        try:
            return json.loads(path.read_text())
        except FileNotFoundError:
            return None

    @staticmethod
    def _write(path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(data))
        tmp.replace(path)

    # ------------------------------------------------------------ settings
    def get_settings(self, user):
        return self._read(self._user_dir(user) / "settings.json")

    def put_settings(self, user, settings):
        with self.lock:
            self._write(self._user_dir(user) / "settings.json", settings)

    def delete_settings(self, user):
        with self.lock:
            (self._user_dir(user) / "settings.json").unlink(missing_ok=True)

    # ------------------------------------------------------------ profiles
    def _handle_path(self, handle):
        if not isinstance(handle, str) or not HANDLE_RE.match(handle):
            raise ValueError("bad handle")
        return self.root / "handles" / f"{handle}.json"

    def get_profile(self, user):
        return self._read(self._user_dir(user) / "profile.json")

    def create_profile(self, user, profile):
        with self.lock:
            path, handle_path = self._user_dir(user) / "profile.json", self._handle_path(profile["handle"])
            if path.exists():
                raise ProfileExists()
            if handle_path.exists():
                raise HandleTaken()
            self._write(handle_path, {"user": user})
            self._write(path, profile)

    def put_profile(self, user, profile):
        with self.lock:
            path = self._user_dir(user) / "profile.json"
            if not path.exists():
                raise KeyError(user)
            self._write(path, profile)

    def delete_profile(self, user, handle):
        with self.lock:
            self._handle_path(handle).unlink(missing_ok=True)
            (self._user_dir(user) / "profile.json").unlink(missing_ok=True)

    def user_for_handle(self, handle):
        try:
            data = self._read(self._handle_path(handle))
        except ValueError:
            return None
        return data["user"] if data else None

    def scan_profiles(self):
        out = []
        for udir in sorted(p for p in (self.root / "table").iterdir() if p.is_dir() and USER_RE.match(p.name)):
            profile = self._read(udir / "profile.json")
            if profile:
                out.append((udir.name, profile))
        return out

    # ------------------------------------------------------------ climbs
    def _climb_path(self, user, climb_id):
        return self._user_dir(user) / "climbs" / f"{climb_id}.json"

    def put_climb(self, user, item):
        with self.lock:
            self._write(self._climb_path(user, item["climb_id"]), item)

    def get_climb(self, user, climb_id):
        return self._read(self._climb_path(user, climb_id))

    def update_climb(self, user, climb_id, changes):
        with self.lock:
            path = self._climb_path(user, climb_id)
            item = self._read(path)
            if item is None:
                raise KeyError(climb_id)
            item.update(changes)
            self._write(path, item)
            return item

    def delete_climb(self, user, climb_id):
        with self.lock:
            self._climb_path(user, climb_id).unlink(missing_ok=True)

    def list_climbs(self, user):
        folder = self._user_dir(user) / "climbs"
        if not folder.exists():
            return []
        items = [self._read(p) for p in sorted(folder.glob("*.json"))]
        return [i for i in items if i]

    def scan_climbs(self):
        """(user, climb) for every local user's climbs (sysop pages)."""
        out = []
        for udir in sorted(p for p in (self.root / "table").iterdir() if p.is_dir() and USER_RE.match(p.name)):
            out += [(udir.name, item) for item in self.list_climbs(udir.name)]
        return out

    # ------------------------------------------------------------ objects
    def presign_upload(self, key, max_bytes):
        return {"method": "POST", "url": self.upload_url,
                "fields": {"key": key, "Content-Type": "application/gpx+xml"},
                "max_bytes": max_bytes}

    def presign_download(self, key, filename):
        # Served by local_server.py, which checks the key belongs to the caller.
        return {"url": f"/local-download?key={quote(key, safe='')}", "expires_in": 300}

    def get_object(self, key):
        try:
            return self._obj(key).read_bytes()
        except FileNotFoundError:
            raise KeyError(key) from None

    def put_object(self, key, data, content_type=None):
        path = self._obj(key)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def delete_objects(self, keys):
        for key in keys:
            self._obj(key).unlink(missing_ok=True)

    def delete_prefix(self, prefix):
        """Delete every object under a prefix ending in "/" (weather-context/<user>/...)."""
        folder = self._obj(prefix.rstrip("/"))
        for path in sorted(folder.rglob("*"), reverse=True) if folder.is_dir() else []:
            path.unlink() if path.is_file() else path.rmdir()
