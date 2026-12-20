"""Collects the licences of every library built into telehand.exe. Usage: third_party.py <output file>"""
import json
import pathlib
import subprocess
import sys

target = "x86_64-pc-windows-msvc"
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# Only what ends up in the program: normal dependencies, not those that just help to build it.
used, todo = set(), [meta["resolve"]["root"]]
while todo:
    node = todo.pop()
    if node in used:
        continue
    used.add(node)
    todo += [d["pkg"] for d in nodes[node]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used.discard(meta["resolve"]["root"])

out = ["Telehand includes these libraries.\n"]
for p in sorted((packages[i] for i in used), key=lambda p: p["name"]):
    out.append("=" * 80 + f"\n{p['name']} {p['version']}  ({p['license']})\n{p['repository'] or ''}\n")
    files = sorted(f for f in pathlib.Path(p["manifest_path"]).parent.iterdir() if f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")) and f.is_file())
    if not files:
        sys.exit(f"No licence file in {p['name']}")
    out += [f.read_text(encoding="utf-8", errors="replace").strip() + "\n" for f in files]
pathlib.Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8")
print(f"{len(used)} libraries")
