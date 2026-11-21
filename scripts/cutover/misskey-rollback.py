"""Prepare a stopped Misskey database copy after a guarded NyatiLake profile-only window."""
import argparse
import hashlib
import re
import subprocess
import sys
import uuid
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlsplit

HERE = Path(__file__).resolve().parent

SOURCE_IDENTITIES = """
SELECT jsonb_build_array(u.id,u."usernameLower",coalesce(u.name,u.username),coalesce(p.description,''),
                         k."publicKey")::text
FROM public."user" u LEFT JOIN public.user_profile p ON p."userId"=u.id
LEFT JOIN public.user_keypair k ON k."userId"=u.id WHERE u.host IS NULL ORDER BY u.id COLLATE "C"
"""
NATIVE_IDENTITIES = """
SELECT jsonb_build_array(k.misskey_id,a.username,a.display_name,a.bio,k.public_key)::text
FROM public.accounts a LEFT JOIN public.federation_local_keys k ON k.account_id=a.id
WHERE a.host IS NULL ORDER BY k.misskey_id COLLATE "C"
"""
PATCH = """
SELECT encode(convert_to(to_jsonb(p)::text,'UTF8'),'hex') FROM (
    SELECT b.source_id, b.display_name old_name,b.bio old_bio,a.display_name new_name,a.bio new_bio
    FROM misskey_rollback.baseline b JOIN public.accounts a ON a.id=b.id
    WHERE (a.display_name,a.bio) IS DISTINCT FROM (b.display_name,b.bio)
) p
"""


class Refusal(Exception):
    pass


class Postgres:
    def __init__(self, args):
        self.prefix = ["docker", "exec", "-i", args.pg_container] if args.pg_container else []
        self.user = ["-U", args.pg_user] if args.pg_user else []

    def command(self, db, tool="psql"):
        return self.prefix + [tool] + self.user + ["-d", db]

    def sql(self, db, statement, **variables):
        command = self.command(db) + ["-XAtq", "-v", "ON_ERROR_STOP=1"]
        for name, value in variables.items():
            command += ["-v", name + "=" + value]
        result = subprocess.run(command, input=statement.encode(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        if result.returncode:
            raise Refusal("Database operation failed. Check frozen inputs, prerequisites and candidate availability.")
        return result.stdout.decode().splitlines()

    def digest(self, args):
        sha = hashlib.sha256()
        with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
            for block in iter(lambda: child.stdout.read(1024 * 1024), b""):
                sha.update(block)
        if child.returncode:
            raise Refusal("Cannot verify all schema objects and rows.")
        return sha.hexdigest()

    def rows_digest(self, db, statement):
        return self.digest(self.command(db) + ["-XAtq", "-v", "ON_ERROR_STOP=1", "-c",
                           "SET TIME ZONE 'UTC'; SET bytea_output='hex'; " + statement])

    def schema_digest(self, db):
        return self.digest(self.command(db, "pg_dump") + ["--schema=public", "--schema-only",
                           "--restrict-key=NyatiLakeRollbackDigest", "--encoding=UTF8"])

    def fingerprint(self, db):
        if self.sql(db, """
            SELECT 1 WHERE EXISTS(SELECT FROM pg_namespace WHERE nspname NOT IN ('public','information_schema')
                           AND NOT starts_with(nspname::text,'pg_')) OR EXISTS(SELECT FROM pg_largeobject_metadata);
        """):
            raise Refusal("Misskey uses additional schemas or large objects outside the verified layout.")
        sha = hashlib.sha256(self.schema_digest(db).encode())
        access = self.sql("postgres", """
            SELECT jsonb_build_array(pg_get_userbyid(datdba),datconnlimit,datcollate,datctype,
                                     pg_encoding_to_char(encoding)) FROM pg_database WHERE datname=:'dbname';
        """, dbname=db)
        if len(access) != 1:
            raise Refusal("Cannot read database ownership and access limits.")
        sha.update(access[0].encode())
        jobs = self.sql(db, """
            SELECT CASE c.relkind WHEN 'r' THEN format(
              'COPY (SELECT to_jsonb(t)::text FROM %s t ORDER BY %s) TO STDOUT', c.oid::regclass,
              coalesce((SELECT string_agg(format('%I',a.attname), ',' ORDER BY k.i)
                FROM pg_constraint p, unnest(p.conkey) WITH ORDINALITY k(num,i), pg_attribute a
                WHERE p.conrelid=c.oid AND p.contype='p' AND a.attrelid=c.oid AND a.attnum=k.num),
                'to_jsonb(t)::text COLLATE "C"'))
              WHEN 'S' THEN format('SELECT last_value,is_called FROM %s', c.oid::regclass)
              ELSE 'unsupported' END
            FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public'
              AND c.relkind IN ('r','S','p','f','m') ORDER BY c.relname COLLATE "C";
        """)
        if not jobs or "unsupported" in jobs:
            raise Refusal("Unsupported Misskey database layout.")
        for job in jobs:
            sha.update(self.rows_digest(db, job).encode())
        return sha.hexdigest()

    def clone(self, source, dest):
        plan = self.sql("postgres", """
            SELECT format('CREATE DATABASE %I TEMPLATE %I OWNER %I CONNECTION LIMIT %s',
                :'dest',d.datname,pg_get_userbyid(d.datdba),d.datconnlimit)
            FROM pg_database d WHERE d.datname=:'source' AND d.datacl IS NULL
              AND d.datallowconn AND NOT d.datistemplate
              AND NOT EXISTS(SELECT FROM pg_db_role_setting WHERE setdatabase=d.oid);
        """, source=source, dest=dest)
        if len(plan) != 1:
            raise Refusal("Database access rules or role-specific settings require a separately reviewed restore.")
        self.sql("postgres", plan[0])

    def drop(self, name):
        self.sql("postgres", f'DROP DATABASE "{name}";')

    @contextmanager
    def snapshot(self, source):
        name = "mkrollback_" + uuid.uuid4().hex
        self.clone(source, name)
        try:
            yield name
        finally:
            self.drop(name)


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["arm", "prepare"])
    parser.add_argument("--nyati-db", required=True, help="Stopped imported database to arm, or stopped final copy")
    parser.add_argument("--misskey-db", required=True, help="Frozen original Misskey database or restored snapshot")
    parser.add_argument("--candidate", help="New database to create for the old software")
    parser.add_argument("--origin", required=True, help="Unchanged original public origin")
    parser.add_argument("--pg-container")
    parser.add_argument("--pg-user")
    args = parser.parse_args()
    names = [args.nyati_db, args.misskey_db] + ([args.candidate] if args.candidate else [])
    if (args.operation == "prepare") != bool(args.candidate):
        parser.error("--candidate is required only for prepare")
    if len(set(names)) != len(names) or any(not re.fullmatch(r"[a-z][a-z0-9_]{0,49}", n)
                                            or n in ("postgres", "template0", "template1") for n in names):
        parser.error("Use distinct application database names with lowercase letters, digits and underscores")
    origin = urlsplit(args.origin)
    if origin.scheme != "https" or not origin.hostname or origin.username is not None or args.origin != "https://" + origin.netloc:
        parser.error("Use an https origin without a path or credentials")
    return args


def arm(pg, args):
    with pg.snapshot(args.misskey_db) as source:
        if pg.rows_digest(source, SOURCE_IDENTITIES) != pg.rows_digest(args.nyati_db, NATIVE_IDENTITIES):
            raise Refusal("Imported local accounts, signing identities or initial profiles differ.")
        fingerprint = pg.fingerprint(source)
    pg.sql(args.nyati_db, (HERE / "misskey-arm.sql").read_text(), origin=args.origin, fingerprint=fingerprint)
    pg.sql(args.nyati_db, "UPDATE misskey_rollback.window SET schema_fingerprint=:'signature';",
           signature=pg.schema_digest(args.nyati_db))
    print("Rollback guard armed. Keep the original Misskey database and object store frozen.")


def prepare(pg, args):
    with pg.snapshot(args.nyati_db) as final:
        window = pg.sql(final, "SELECT misskey_fingerprint,schema_fingerprint FROM misskey_rollback.window WHERE origin=:'origin';", origin=args.origin)
        if len(window) != 1 or window[0].count("|") != 1:
            raise Refusal("No matching pre-write guard for this origin.")
        fingerprint, schema = window[0].split("|")
        if pg.schema_digest(final) != schema:
            raise Refusal("NyatiLake schema or guard triggers changed.")
        if pg.sql(final, "SELECT 1 FROM misskey_rollback.disallowed LIMIT 1;"):
            raise Refusal("Writes outside imported local display names and bios occurred. Preserve NyatiLake.")
        edits = pg.sql(final, PATCH)
    if any(not re.fullmatch(r"[0-9a-f]+", item) for item in edits):
        raise Refusal("Unexpected database text encoding.")
    pg.clone(args.misskey_db, args.candidate)
    try:
        if pg.fingerprint(args.candidate) != fingerprint:
            raise Refusal("The frozen Misskey database differs from its pre-write snapshot.")
        patch = "BEGIN; CREATE TEMP TABLE patch(hex text) ON COMMIT DROP; COPY patch FROM STDIN;\n"
        pg.sql(args.candidate, patch + "".join(item + "\n" for item in edits) + "\\.\n" +
               (HERE / "misskey-apply.sql").read_text())
    except BaseException:
        pg.drop(args.candidate)
        raise
    print(f"Prepared a separate Misskey database with {len(edits)} changed local profiles. Traffic is still unchanged.")


if __name__ == "__main__":
    try:
        args = parse_args()
        (arm if args.operation == "arm" else prepare)(Postgres(args), args)
    except (Refusal, OSError) as exc:
        sys.exit(str(exc))
