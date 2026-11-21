"""Compare two stopped NyatiLake databases and their private object stores."""
import argparse
import hashlib
import json
import subprocess
import sys
from contextlib import contextmanager


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-db", required=True)
    parser.add_argument("--restored-db", required=True)
    parser.add_argument("--source-bucket", required=True, help="mc alias/bucket")
    parser.add_argument("--restored-bucket", required=True, help="mc alias/bucket")
    parser.add_argument("--pg-container", help="run psql in this container")
    parser.add_argument("--s3-container", help="run mc in this container")
    parser.add_argument("--pg-user")
    args = parser.parse_args()
    if args.source_db == args.restored_db or args.source_bucket.rstrip("/") == args.restored_bucket.rstrip("/"):
        parser.error("Supply distinct databases and distinct buckets")
    return args


@contextmanager
def output(argv):
    with subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        try:
            yield process.stdout
        finally:
            process.stdout.close()
        if process.wait() != 0:
            raise ValueError("A database or object-storage read failed")


def digest(stream):
    sha = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        sha.update(block)
    return sha.digest()


def client(name, container):
    return ["docker", "exec", "-i", container, name] if container else [name]


def query(command, db, sql):
    return command + ["-XAtq", "-v", "ON_ERROR_STOP=1", "-d", db, "-c",
                      "SET TIME ZONE 'UTC'; SET bytea_output='hex'; " + sql]


def tables(command, db):
    sql = """
        SELECT c.relname, format('COPY (SELECT to_jsonb(t)::text FROM %I.%I t ORDER BY %s) TO STDOUT',
          n.nspname, c.relname, (SELECT string_agg(format('%I', a.attname), ',' ORDER BY k.i)
            FROM unnest(p.conkey) WITH ORDINALITY k(num,i)
            JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum=k.num))
        FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
        LEFT JOIN pg_constraint p ON p.conrelid=c.oid AND p.contype='p'
        WHERE n.nspname='public' AND c.relkind IN ('r','p') ORDER BY c.relname
    """
    with output(query(command, db, sql)) as stream:
        result = dict(line.decode().rstrip("\n").split("|", 1) for line in stream)
    if not {"accounts", "notes", "media", "__diesel_schema_migrations"} <= result.keys():
        raise ValueError("Missing NyatiLake tables")
    return result


def objects(command, bucket):
    with output(command + ["ls", "--recursive", "--json", bucket.rstrip("/") + "/"]) as stream:
        inventory = {}
        for raw in stream:
            entry = json.loads(raw)
            if entry.get("status") != "success":
                raise ValueError("Object listing failed")
            if entry["type"] == "file":
                inventory[entry["key"]] = entry["size"]
        return inventory


def compare(args):
    pg = client("psql", args.pg_container)
    if args.pg_user:
        pg += ["-U", args.pg_user]
    s3 = client("mc", args.s3_container)
    sources = tables(pg, args.source_db)
    if sources != tables(pg, args.restored_db):
        raise ValueError("Table or primary key inventory differs")
    for name, sql in sources.items():
        with output(query(pg, args.source_db, sql)) as src, output(query(pg, args.restored_db, sql)) as dst:
            if digest(src) != digest(dst):
                raise ValueError("Row checksum differs in " + name)
    objects_by_key = objects(s3, args.source_bucket)
    if objects_by_key != objects(s3, args.restored_bucket):
        raise ValueError("Object keys or sizes differ")
    required = "SELECT storage_key FROM media UNION SELECT coalesce(to_jsonb(e)->>'storage_key','emojis/' || name || '.webp') FROM custom_emojis e"
    with output(query(pg, args.restored_db, required)) as stream:
        if any(line.decode().rstrip("\n") not in objects_by_key for line in stream):
            raise ValueError("A registered attachment or emoji is missing from both buckets")
    for key in objects_by_key:
        with output(s3 + ["cat", args.source_bucket.rstrip("/") + "/" + key]) as src, output(
            s3 + ["cat", args.restored_bucket.rstrip("/") + "/" + key]
        ) as dst:
            if digest(src) != digest(dst):
                raise ValueError("Object byte checksum differs")
    print(f"Matched {len(sources)} tables and {len(objects_by_key)} objects ({sum(objects_by_key.values())} bytes)")


if __name__ == "__main__":
    try:
        compare(options())
    except (ValueError, OSError, KeyError) as error:
        sys.exit(str(error))
