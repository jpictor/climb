"""
Sign-in for the research CLI.

OAuth 2.0 authorization code + PKCE against the app's Cognito Hosted UI, with
the browser sent back to a one-shot server on localhost (the research sign-in
client only accepts http://localhost:<CALLBACK_PORT>/callback). Tokens are
kept per environment in ~/.config/climb-lab/<env>.json, readable only by you.
Access tokens last an hour and refresh on their own; the refresh token lasts
30 days. `logout` revokes it.
"""

import base64
import hashlib
import json
import os
import secrets
import socket
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import webbrowser
from http.server import BaseHTTPRequestHandler, HTTPServer

from . import config


class AuthError(Exception):
    pass


_PAGE = (b'<!doctype html><meta charset="utf-8"><title>climb-lab</title>'
         b'<body style="font:16px -apple-system,system-ui,sans-serif;padding:48px;background:#0b1016;color:#e8eef5">'
         b"<h1>%s</h1><p>%s</p></body>")


def site_config(env):
    """The deployed site's public config.json (Hosted UI domain and the research client ID)."""
    req = urllib.request.Request(config.site(env) + "/config.json",
                                 headers={"User-Agent": config.USER_AGENT, "Cache-Control": "no-cache"})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            cfg = json.loads(r.read())
    except (urllib.error.URLError, ValueError) as e:
        raise AuthError(f"could not read {env} sign-in settings: {e}") from None
    if cfg.get("mode") != "cognito":
        raise AuthError(f"{env} does not use Cognito sign-in")
    if not cfg.get("researchClientId"):
        raise AuthError(f"{env} has no research sign-in client (set researchClient in app/infra/environments.json and deploy)")
    return cfg


def _token_path(env):
    return config.TOKEN_DIR / f"{env}.json"


def _save(env, data):
    config.TOKEN_DIR.mkdir(parents=True, exist_ok=True)
    os.chmod(config.TOKEN_DIR, 0o700)
    path = _token_path(env)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(data, f)
    os.chmod(path, 0o600)  # in case the file already existed with looser permissions


def _load(env):
    try:
        return json.loads(_token_path(env).read_text())
    except FileNotFoundError:
        return None


def _post_form(url, fields):
    req = urllib.request.Request(url, data=urllib.parse.urlencode(fields).encode(), method="POST",
                                 headers={"Content-Type": "application/x-www-form-urlencoded",
                                          "User-Agent": config.USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            body = r.read()
    except urllib.error.HTTPError as e:
        try:
            err = json.loads(e.read()).get("error", "")
        except ValueError:
            err = ""
        raise AuthError(f"HTTP {e.code} from {urllib.parse.urlsplit(url).path} {err}".strip()) from None
    except urllib.error.URLError as e:
        raise AuthError(f"could not reach {urllib.parse.urlsplit(url).netloc}: {e.reason}") from None
    return json.loads(body) if body else {}


def _claims(jwt):
    """A JWT's payload, for display only (not verified; the API verifies tokens)."""
    try:
        part = jwt.split(".")[1]
        return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))
    except (IndexError, ValueError):
        return {}


def _store_tokens(env, domain, client_id, tok, refresh_token=None):
    claims = _claims(tok.get("id_token") or "")
    data = {
        "domain": domain,
        "client_id": client_id,
        "access_token": tok["access_token"],
        "refresh_token": tok.get("refresh_token") or refresh_token,
        "expires_at": time.time() + int(tok.get("expires_in", 3600)),
        "email": claims.get("email"),
        "sub": claims.get("sub"),
    }
    _save(env, data)
    return data


def _callback_servers(handler):
    """One-shot HTTP servers on the loopback addresses (IPv4 required, IPv6 if available)."""
    servers = []
    for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
        cls = type("LoopbackServer", (HTTPServer,), {"address_family": family})
        try:
            servers.append(cls((host, config.CALLBACK_PORT), handler))
        except OSError as e:
            if family == socket.AF_INET:
                for s in servers:
                    s.server_close()
                raise AuthError(f"can't listen on localhost:{config.CALLBACK_PORT} ({e.strerror}); "
                                "is another climb-lab login running?") from None
    return servers


def login(env, open_browser=True, timeout_s=300):
    cfg = site_config(env)
    domain, client_id = cfg["cognitoDomain"], cfg["researchClientId"]
    verifier = secrets.token_urlsafe(64)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    state = secrets.token_urlsafe(24)
    result, done = {}, threading.Event()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def _page(self, status, title, text):
            body = _PAGE % (title.encode(), text.encode())
            self.send_response(status)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            u = urllib.parse.urlsplit(self.path)
            if u.path != config.CALLBACK_PATH:
                self.send_response(404)
                self.end_headers()
                return
            q = urllib.parse.parse_qs(u.query)
            if not secrets.compare_digest(q.get("state", [""])[0], state):
                self._page(400, "Sign-in not accepted", "This sign-in didn't come from your climb-lab login. Run it again.")
                return
            if "error" in q:
                result["error"] = q.get("error_description", q["error"])[0]
                self._page(400, "Sign-in failed", "Go back to the terminal for details.")
            else:
                result["code"] = q.get("code", [""])[0]
                self._page(200, "Signed in to climb-lab", "You can close this tab and go back to the terminal.")
            done.set()

    servers = _callback_servers(Handler)
    for s in servers:
        threading.Thread(target=s.serve_forever, daemon=True).start()
    url = f"{domain}/oauth2/authorize?" + urllib.parse.urlencode({
        "response_type": "code", "client_id": client_id, "redirect_uri": config.REDIRECT_URI,
        "scope": "openid email profile", "state": state,
        "code_challenge": challenge, "code_challenge_method": "S256",
    })
    print(f"Sign in to Climb ({env}) in your browser. If it doesn't open, go to:\n\n  {url}\n", flush=True)
    if open_browser:
        webbrowser.open(url)
    try:
        if not done.wait(timeout_s):
            raise AuthError(f"no sign-in within {timeout_s // 60} minutes")
    finally:
        for s in servers:
            s.shutdown()
            s.server_close()
    if "error" in result:
        raise AuthError(f"sign-in failed: {result['error']}")
    tok = _post_form(f"{domain}/oauth2/token", {
        "grant_type": "authorization_code", "client_id": client_id, "code": result["code"],
        "redirect_uri": config.REDIRECT_URI, "code_verifier": verifier,
    })
    return _store_tokens(env, domain, client_id, tok)


def access_token(env):
    """A valid access token for the environment, refreshed if it is about to expire."""
    data = _load(env)
    if not data:
        raise AuthError(f"not signed in to {env}; run: research/climb-lab --env {env} login")
    if data["expires_at"] - 120 > time.time():
        return data["access_token"]
    if not data.get("refresh_token"):
        raise AuthError(f"the {env} session expired; run: research/climb-lab --env {env} login")
    try:
        tok = _post_form(f"{data['domain']}/oauth2/token", {
            "grant_type": "refresh_token", "client_id": data["client_id"], "refresh_token": data["refresh_token"],
        })
    except AuthError as e:
        raise AuthError(f"could not refresh the {env} session ({e}); run: research/climb-lab --env {env} login") from None
    return _store_tokens(env, data["domain"], data["client_id"], tok, refresh_token=data["refresh_token"])["access_token"]


def whoami(env):
    data = _load(env)
    if not data:
        return None
    return {"email": data.get("email"), "sub": data.get("sub"), "access_expires_at": data.get("expires_at")}


def logout(env):
    """Revoke the refresh token and forget the session. False if there was none."""
    data = _load(env)
    if not data:
        return False
    if data.get("refresh_token"):
        try:
            _post_form(f"{data['domain']}/oauth2/revoke", {"token": data["refresh_token"], "client_id": data["client_id"]})
        except AuthError as e:
            print(f"warning: could not revoke the session on the server: {e}")
    _token_path(env).unlink(missing_ok=True)
    return True
