#!/usr/bin/env python3
"""Write an upgrade-test database with an official older server binary.

Usage: make_upgrade_fixtures.py <genesis-db-server> <output-dir> [port]

The data is synthetic. The output directory must not exist. It will hold the
database exactly as the old server left it after SIGTERM, including the
throwaway swarm identity that this run created.
"""
import json, os, signal, subprocess, sys, time, urllib.request

server, out = sys.argv[1], sys.argv[2]
port = sys.argv[3] if len(sys.argv) > 3 else "38271"
if os.path.exists(out):
    sys.exit(f"{out} already exists")
base = f"http://127.0.0.1:{port}"


def call(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data, {"content-type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as res:
            return json.load(res)
    except urllib.error.HTTPError as err:
        sys.exit(f"{path}: HTTP {err.code}: {err.read().decode()}")


def vector(i):
    # Real-valued on purpose: this is what exposed the v0.2.10 float defect.
    return [((i * 7 + j * 3) % 11) / 7.0 + j / 13.0 + (i * (j + 1)) / 997.0 for j in range(8)]


env = dict(os.environ, GENESIS_DATA_DIR=out, GENESIS_HOST="127.0.0.1", GENESIS_PORT=port)
env.pop("GENESIS_API_KEY", None)
env.pop("GENESIS_RETENTION", None)
proc = subprocess.Popen([server], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
try:
    for _ in range(100):
        try:
            urllib.request.urlopen(base + "/v1/version", timeout=1)
            break
        except OSError:
            time.sleep(0.1)
    else:
        sys.exit("server did not start")

    call("/v1/collection/create", {"name": "upg", "model": "synthetic", "dim": 8})
    for i in range(40):
        call("/v1/node/add", {"id": f"n{i}", "labels": ["Doc"], "props": {"i": i, "ratio": i / 7.0},
                              "embedding": vector(i), "collection": "upg"})
    for i in range(20):
        call("/v1/edge/add", {"id": f"e{i}", "from": f"n{i}", "to": f"n{i + 1}", "rel": "NEXT"})
    call("/v1/edge/retract", {"id": "e3"})
    call("/v1/node/supersede", {"id": "n5", "new_props": {"i": 5, "revised": True}})

    col = lambda name, kind: {"name": name, "column_type": kind, "nullable": False}
    call("/v1/relational/schema", {"namespace": "upgrade", "schema_version": 1,
        "package_id": "6f1d2c3a-0000-4000-8000-000000000001", "tables": [{
        "name": "item", "columns": [col("id", "Text"), col("qty", "Integer")],
        "primary_key": ["id"], "foreign_keys": [], "indexes": []}]})

    def mutate(mutation_id, ops):
        call("/v1/relational/mutate", {"mutation_id": mutation_id, "namespace": "upgrade",
                                       "schema_version": 1, "operations": ops})

    op = lambda kind, values, key=None: {"table": "item", "kind": kind, "values": values, "key": key}
    mutate("6f1d2c3a-0000-4000-8000-000000000011", [op("Insert", {"id": k, "qty": q}) for k, q in (("a", 1), ("b", 2), ("c", 3))])
    mutate("6f1d2c3a-0000-4000-8000-000000000012", [op("Update", {"qty": 20}, {"id": "b"})])
    mutate("6f1d2c3a-0000-4000-8000-000000000013", [op("Delete", {}, {"id": "c"})])

    # What the old server itself reports; the upgrade test compares against it.
    status = call("/v1/status")
    hits = call("/v1/search/hybrid", {"query_vector": vector(12), "k": 3, "collection": "upg"})
    seen = {"nodes": status["node_count"], "edges": status["edge_count"],
            "nearest": [hit["node"]["id"] for hit in hits]}
finally:
    proc.send_signal(signal.SIGTERM)
    proc.wait(timeout=120)
with open(out.rstrip("/") + ".expected.json", "w") as fh:
    json.dump(seen, fh, indent=2)
print("written", out, seen)
