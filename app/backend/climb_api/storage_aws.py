"""
AWS storage: DynamoDB for climb items, settings and profiles, S3 for files.

Table keys: pk = "USER#<sub>", sk = "CLIMB#<id>" | "SETTINGS" | "PROFILE",
and pk = "HANDLE#<handle>", sk = "HANDLE" for each profile address (user = the
owner's sub), which keeps addresses unique. Item attributes are plain
strings/numbers; the per-climb summary, the climber's labels, the state of a
background re-analysis, the conditions estimate, settings and the profile are
stored as JSON strings (summary_json, labels_json, reanalysis_json,
weather_json, settings_json, profile_json) to avoid Decimal round-trips.
"""

import json
from decimal import Decimal
from urllib.parse import quote

from datetime import timezone

import boto3
from boto3.dynamodb.conditions import Attr, Key
from botocore.config import Config
from botocore.exceptions import ClientError

from .service import HandleTaken, ProfileExists

UPLOAD_URL_TTL_S = 300
DOWNLOAD_URL_TTL_S = 300
SCALARS = ("climb_id", "status", "filename", "label", "pack_weight", "uploaded_at",
           "processed_at", "error", "date", "analyzer_version", "analyzer_build")
JSON_FIELDS = {"summary": "summary_json", "labels": "labels_json", "reanalysis": "reanalysis_json",
               "weather": "weather_json"}


def _plain(v):
    if isinstance(v, Decimal):
        return int(v) if v == v.to_integral_value() else float(v)
    return v


class AwsStore:
    def __init__(self, table_name, bucket, region=None, session=None):
        """`session`: a boto3 Session to use (admin scripts pass scoped credentials); default chain otherwise."""
        session = session or boto3.session.Session(region_name=region)
        self.region = session.region_name
        self.table = session.resource("dynamodb").Table(table_name)
        self.bucket = bucket
        self.s3 = session.client(
            "s3", endpoint_url=f"https://s3.{self.region}.amazonaws.com",
            config=Config(signature_version="s3v4", s3={"addressing_style": "virtual"}),
        )

    @staticmethod
    def _pk(user):
        return f"USER#{user}"

    # ------------------------------------------------------------ item mapping
    @staticmethod
    def _to_item(item):
        out = {}
        for k in SCALARS:
            v = item.get(k)
            if isinstance(v, float):
                v = Decimal(str(v))
            out[k] = v
        for k, attr in JSON_FIELDS.items():
            out[attr] = json.dumps(item[k]) if item.get(k) is not None else None
        return out

    @staticmethod
    def _from_item(raw):
        item = {k: _plain(raw.get(k)) for k in SCALARS}
        for k, attr in JSON_FIELDS.items():
            s = raw.get(attr)
            item[k] = json.loads(s) if s else None
        return item

    # ------------------------------------------------------------ settings
    def get_settings(self, user):
        r = self.table.get_item(Key={"pk": self._pk(user), "sk": "SETTINGS"}).get("Item")
        if not r:
            return None
        return json.loads(r["settings_json"])

    def put_settings(self, user, settings):
        self.table.put_item(Item={"pk": self._pk(user), "sk": "SETTINGS",
                                  "settings_json": json.dumps(settings)})

    def delete_settings(self, user):
        self.table.delete_item(Key={"pk": self._pk(user), "sk": "SETTINGS"})

    # ------------------------------------------------------------ profiles
    @staticmethod
    def _handle_key(handle):
        return {"pk": f"HANDLE#{handle}", "sk": "HANDLE"}

    def get_profile(self, user):
        r = self.table.get_item(Key={"pk": self._pk(user), "sk": "PROFILE"}).get("Item")
        return json.loads(r["profile_json"]) if r else None

    def create_profile(self, user, profile):
        """Claim the profile's address and write the profile in one transaction."""
        try:
            self.table.meta.client.transact_write_items(TransactItems=[
                {"Put": {"TableName": self.table.name, "ConditionExpression": "attribute_not_exists(pk)",
                         "Item": {**self._handle_key(profile["handle"]), "user": user}}},
                {"Put": {"TableName": self.table.name, "ConditionExpression": "attribute_not_exists(pk)",
                         "Item": {"pk": self._pk(user), "sk": "PROFILE", "profile_json": json.dumps(profile)}}},
            ])
        except ClientError as e:
            if e.response["Error"]["Code"] != "TransactionCanceledException":
                raise
            reasons = [r.get("Code") for r in e.response.get("CancellationReasons", [])]
            if len(reasons) > 1 and reasons[1] == "ConditionalCheckFailed":
                raise ProfileExists() from None
            if reasons and reasons[0] == "ConditionalCheckFailed":
                raise HandleTaken() from None
            raise

    def put_profile(self, user, profile):
        """Replace an existing profile (its address doesn't change)."""
        self.table.put_item(Item={"pk": self._pk(user), "sk": "PROFILE", "profile_json": json.dumps(profile)},
                            ConditionExpression="attribute_exists(pk)")

    def delete_profile(self, user, handle):
        self.table.delete_item(Key=self._handle_key(handle))
        self.table.delete_item(Key={"pk": self._pk(user), "sk": "PROFILE"})

    def user_for_handle(self, handle):
        r = self.table.get_item(Key=self._handle_key(handle)).get("Item")
        return r["user"] if r else None

    def scan_profiles(self):
        """(user, profile) for every account that has a profile (the People page, sysop pages)."""
        out, kwargs = [], {"FilterExpression": Attr("sk").eq("PROFILE"), "ProjectionExpression": "pk, profile_json"}
        while True:
            r = self.table.scan(**kwargs)
            out += [(raw["pk"][len("USER#"):], json.loads(raw["profile_json"])) for raw in r.get("Items", [])]
            if "LastEvaluatedKey" not in r:
                return out
            kwargs["ExclusiveStartKey"] = r["LastEvaluatedKey"]

    # ------------------------------------------------------------ climbs
    def put_climb(self, user, item):
        row = self._to_item(item)
        row.update({"pk": self._pk(user), "sk": f"CLIMB#{item['climb_id']}"})
        self.table.put_item(Item=row)

    def get_climb(self, user, climb_id):
        r = self.table.get_item(Key={"pk": self._pk(user), "sk": f"CLIMB#{climb_id}"}).get("Item")
        return self._from_item(r) if r else None

    def update_climb(self, user, climb_id, changes):
        names, values, sets = {}, {}, []
        for i, (k, v) in enumerate(changes.items()):
            if k in JSON_FIELDS:
                k, v = JSON_FIELDS[k], (json.dumps(v) if v is not None else None)
            elif k not in SCALARS:
                raise ValueError(f"unknown field {k}")
            elif isinstance(v, float):
                v = Decimal(str(v))
            names[f"#f{i}"] = k
            values[f":v{i}"] = v
            sets.append(f"#f{i} = :v{i}")
        try:
            r = self.table.update_item(
                Key={"pk": self._pk(user), "sk": f"CLIMB#{climb_id}"},
                UpdateExpression="SET " + ", ".join(sets),
                ConditionExpression="attribute_exists(pk)",
                ExpressionAttributeNames=names, ExpressionAttributeValues=values,
                ReturnValues="ALL_NEW",
            )
        except ClientError as e:
            if e.response["Error"]["Code"] == "ConditionalCheckFailedException":
                raise KeyError(climb_id) from None
            raise
        return self._from_item(r["Attributes"])

    def delete_climb(self, user, climb_id):
        self.table.delete_item(Key={"pk": self._pk(user), "sk": f"CLIMB#{climb_id}"})

    def list_climbs(self, user):
        items, kwargs = [], {
            "KeyConditionExpression": Key("pk").eq(self._pk(user)) & Key("sk").begins_with("CLIMB#"),
        }
        while True:
            r = self.table.query(**kwargs)
            items += [self._from_item(i) for i in r.get("Items", [])]
            if "LastEvaluatedKey" not in r:
                return items
            kwargs["ExclusiveStartKey"] = r["LastEvaluatedKey"]

    def scan_climbs(self):
        """
        (user, climb) for every account's climbs, for sysop pages and the site-wide re-analysis. Reads status
        fields only, not results.
        """
        out, kwargs = [], {
            "FilterExpression": Attr("sk").begins_with("CLIMB#"),
            "ProjectionExpression": "pk, sk, climb_id, #st, analyzer_version, analyzer_build, reanalysis_json, "
                                    "uploaded_at, processed_at, #dt, filename, labels_json, weather_json",
            "ExpressionAttributeNames": {"#st": "status", "#dt": "date"},
        }
        while True:
            r = self.table.scan(**kwargs)
            out += [(raw["pk"][len("USER#"):], self._from_item(raw)) for raw in r.get("Items", [])]
            if "LastEvaluatedKey" not in r:
                return out
            kwargs["ExclusiveStartKey"] = r["LastEvaluatedKey"]

    # ------------------------------------------------------------ objects
    def presign_upload(self, key, max_bytes):
        post = self.s3.generate_presigned_post(
            Bucket=self.bucket, Key=key,
            Fields={"Content-Type": "application/gpx+xml"},
            Conditions=[{"Content-Type": "application/gpx+xml"}, ["content-length-range", 1, max_bytes]],
            ExpiresIn=UPLOAD_URL_TTL_S,
        )
        return {"method": "POST", "url": post["url"], "fields": post["fields"], "max_bytes": max_bytes}

    def presign_download(self, key, filename):
        """Short-lived GET link that downloads the object under its original file name."""
        url = self.s3.generate_presigned_url(
            "get_object",
            Params={"Bucket": self.bucket, "Key": key,
                    "ResponseContentDisposition": f"attachment; filename*=UTF-8''{quote(filename, safe='')}",
                    "ResponseContentType": "application/gpx+xml"},
            ExpiresIn=DOWNLOAD_URL_TTL_S,
        )
        return {"url": url, "expires_in": DOWNLOAD_URL_TTL_S}

    def get_object(self, key):
        try:
            return self.s3.get_object(Bucket=self.bucket, Key=key)["Body"].read()
        except ClientError as e:
            if e.response["Error"]["Code"] in ("NoSuchKey", "404"):
                raise KeyError(key) from None
            raise

    def put_object(self, key, data, content_type=None):
        self.s3.put_object(Bucket=self.bucket, Key=key, Body=data,
                           ContentType=content_type or "application/octet-stream")

    def delete_objects(self, keys):
        keys = list(keys)
        for i in range(0, len(keys), 1000):
            chunk = [{"Key": k} for k in keys[i:i + 1000]]
            if chunk:
                self.s3.delete_objects(Bucket=self.bucket, Delete={"Objects": chunk, "Quiet": True})

    def delete_prefix(self, prefix):
        """Delete every object under a prefix (a climb's or an account's weather-context/ objects)."""
        kwargs = {"Bucket": self.bucket, "Prefix": prefix}
        while True:
            r = self.s3.list_objects_v2(**kwargs)
            self.delete_objects(o["Key"] for o in r.get("Contents", []))
            if not r.get("IsTruncated"):
                return
            kwargs["ContinuationToken"] = r["NextContinuationToken"]


class CognitoDirectory:
    """Accounts in the user pool, read-only, for sysop pages (cognito-idp:ListUsers, ListUsersInGroup)."""

    def __init__(self, pool_id, region=None, session=None):
        session = session or boto3.session.Session(region_name=region)
        self.pool_id = pool_id
        self.client = session.client("cognito-idp")

    @staticmethod
    def _user(u):
        a = {x["Name"]: x["Value"] for x in u.get("Attributes", [])}
        created = u.get("UserCreateDate")
        return {
            "id": a.get("sub") or u["Username"],
            "email": a.get("email"),
            "status": u.get("UserStatus"),
            "enabled": bool(u.get("Enabled", True)),
            "created": created.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ") if created else None,
        }

    def list_users(self):
        out, kwargs = [], {"UserPoolId": self.pool_id, "Limit": 60}
        while True:
            r = self.client.list_users(**kwargs)
            out += [self._user(u) for u in r.get("Users", [])]
            if not r.get("PaginationToken"):
                return out
            kwargs["PaginationToken"] = r["PaginationToken"]

    def group_members(self, group):
        """User ids (sub) in a group."""
        ids, kwargs = set(), {"UserPoolId": self.pool_id, "GroupName": group, "Limit": 60}
        while True:
            r = self.client.list_users_in_group(**kwargs)
            ids |= {self._user(u)["id"] for u in r.get("Users", [])}
            if not r.get("NextToken"):
                return ids
            kwargs["NextToken"] = r["NextToken"]
