"""
Tiny HTTP router shared by the Lambda API handler and the local dev server.

dispatch(service, user, method, path, body_bytes, groups) -> (status, payload)
`user` must already be authenticated by the caller (JWT authorizer in AWS,
dev user locally), or None; `groups` are the caller's Cognito groups from the
same validated token. Each route says who may call it: "user" routes answer
401 without a user, "sysop" routes 403 unless the caller is in the sysop
group, and "public" routes (/api/public/*, public profiles) need nobody. In
AWS only /api/public/* is reachable without a token (api_stack.py). Payload
is a JSON-serializable object or None.
"""

import json
import logging
import re

from .service import ApiError, check_user

log = logging.getLogger("climb_api")
MAX_JSON_BYTES = 64 * 1024
SYSOP_GROUP = "sysop"

USER, SYSOP, PUBLIC = "user", "sysop", "public"

# (method, path, handler(service, user, body, match, groups), who may call it)
ROUTES = [
    ("GET", r"^/api/me$", lambda s, u, b, m, g: s.me(u, sysop=SYSOP_GROUP in g), USER),
    ("PUT", r"^/api/me/settings$", lambda s, u, b, m, g: s.put_settings(u, b), USER),
    ("POST", r"^/api/me/profile$", lambda s, u, b, m, g: s.create_profile(u, b), USER),
    ("PUT", r"^/api/me/profile$", lambda s, u, b, m, g: s.update_profile(u, b), USER),
    ("DELETE", r"^/api/me/data$", lambda s, u, b, m, g: s.delete_all_data(u), USER),
    ("POST", r"^/api/uploads$", lambda s, u, b, m, g: s.create_upload(u, b), USER),
    ("GET", r"^/api/climbs$", lambda s, u, b, m, g: s.list_climbs(u), USER),
    ("GET", r"^/api/climbs/([^/]+)$", lambda s, u, b, m, g: s.get_climb(u, m.group(1)), USER),
    ("PATCH", r"^/api/climbs/([^/]+)$", lambda s, u, b, m, g: s.update_climb(u, m.group(1), b), USER),
    ("DELETE", r"^/api/climbs/([^/]+)$", lambda s, u, b, m, g: s.delete_climb(u, m.group(1)), USER),
    ("POST", r"^/api/climbs/([^/]+)/reprocess$", lambda s, u, b, m, g: s.reprocess(u, m.group(1)), USER),
    ("GET", r"^/api/climbs/([^/]+)/weather$", lambda s, u, b, m, g: s.get_weather(u, m.group(1)), USER),
    ("POST", r"^/api/climbs/([^/]+)/weather$", lambda s, u, b, m, g: s.refresh_weather(u, m.group(1)), USER),
    ("PUT", r"^/api/climbs/([^/]+)/labels$", lambda s, u, b, m, g: s.put_labels(u, m.group(1), b), USER),
    ("GET", r"^/api/climbs/([^/]+)/gpx$", lambda s, u, b, m, g: s.gpx_download(u, m.group(1)), USER),
    ("POST", r"^/api/reprocess$", lambda s, u, b, m, g: s.reprocess_all(u, b), USER),
    ("GET", r"^/api/report$", lambda s, u, b, m, g: s.get_report(u), USER),
    ("GET", r"^/api/report/master$", lambda s, u, b, m, g: s.master_analysis(u), USER),
    ("GET", r"^/api/sysop/overview$", lambda s, u, b, m, g: s.sysop_overview(), SYSOP),
    ("GET", r"^/api/sysop/users$", lambda s, u, b, m, g: s.sysop_users(), SYSOP),
    ("POST", r"^/api/sysop/reprocess$", lambda s, u, b, m, g: s.sysop_reprocess(b), SYSOP),
    ("POST", r"^/api/sysop/weather/backfill$", lambda s, u, b, m, g: s.sysop_weather_backfill(b), SYSOP),
    # Public profiles: readable without signing in. Private and unknown profiles both answer 404.
    ("GET", r"^/api/public/people$", lambda s, u, b, m, g: s.people(), PUBLIC),
    ("GET", r"^/api/public/u/([^/]+)$", lambda s, u, b, m, g: s.public_profile(m.group(1)), PUBLIC),
    ("GET", r"^/api/public/u/([^/]+)/climbs/([^/]+)$",
     lambda s, u, b, m, g: s.public_climb_detail(m.group(1), m.group(2)), PUBLIC),
    ("GET", r"^/api/public/u/([^/]+)/report$", lambda s, u, b, m, g: s.public_report(m.group(1)), PUBLIC),
    # Browser error reports: anyone can send one (errors happen before sign-in too). It's only logged.
    ("POST", r"^/api/public/client-errors$", lambda s, u, b, m, g: s.client_error(b), PUBLIC),
]
_COMPILED = [(method, re.compile(pattern), fn, access) for method, pattern, fn, access in ROUTES]


def parse_groups(claim):
    """
    Cognito groups from the cognito:groups claim. API Gateway HTTP APIs pass
    array claims as a string such as "[sysop]" or "[a b]"; a JSON list or a
    real list work too.
    """
    if claim is None:
        return frozenset()
    if isinstance(claim, (list, tuple, set, frozenset)):
        return frozenset(str(g) for g in claim)
    text = str(claim).strip()
    if text.startswith("[") and text.endswith("]"):
        try:
            value = json.loads(text)
            if isinstance(value, list):
                return frozenset(str(g) for g in value)
        except ValueError:
            pass
        text = text[1:-1]
    return frozenset(g for g in re.split(r"[\s,]+", text) if g)


def parse_json(body_bytes):
    if not body_bytes:
        return {}
    if len(body_bytes) > MAX_JSON_BYTES:
        raise ApiError(413, "request body too large")
    try:
        data = json.loads(body_bytes)
    except (ValueError, UnicodeDecodeError):
        raise ApiError(400, "request body must be JSON") from None
    if not isinstance(data, dict):
        raise ApiError(400, "request body must be a JSON object")
    return data


def dispatch(service, user, method, path, body_bytes, groups=frozenset()):
    method = (method or "").upper()
    path_matched = False
    for m_method, regex, fn, access in _COMPILED:
        match = regex.match(path or "")
        if not match:
            continue
        path_matched = True
        if m_method != method:
            continue
        try:
            if access != PUBLIC:
                check_user(user)
            if access == SYSOP and SYSOP_GROUP not in groups:
                raise ApiError(403, "only for system operators")
            body = parse_json(body_bytes) if method in ("POST", "PUT", "PATCH") else {}
            result = fn(service, user, body, match, groups)
            return (204, None) if result is None else (200, result)
        except ApiError as e:
            return e.status, {"error": e.message}
        except Exception:
            log.exception("unhandled error on %s %s", method, path)
            return 500, {"error": "internal error"}
    if path_matched:
        return 405, {"error": "method not allowed"}
    return 404, {"error": "not found"}
