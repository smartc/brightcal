"""Write THIRD-PARTY-LICENSES.txt: every Rust crate built into BrightCAL
(Windows target), its licence, and the licence/notice files it ships.

    cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-gnu > meta.json
    python tools/third_party_licenses.py meta.json THIRD-PARTY-LICENSES.txt
"""
import json, os, sys

meta = json.load(open(sys.argv[1], encoding="utf-8"))
out = sys.argv[2]
pk = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
root = meta["resolve"]["root"]
seen, stack = set(), [root]
while stack:
    i = stack.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] in (None, "normal") for k in d["dep_kinds"]):
            stack.append(d["pkg"])
seen.discard(root)
crates = sorted((pk[i] for i in seen), key=lambda p: (p["name"], p["version"]))
lines = [
    "BrightCAL - third-party software",
    "=================================",
    "",
    "BrightCAL is distributed under the GNU General Public License v3.0 (see LICENSE).",
    "It is built with the following open-source Rust crates. Their licences are",
    "reproduced below as shipped with each crate. Where a crate offers a choice",
    "(e.g. \"MIT OR Apache-2.0\"), BrightCAL uses it under a GPL-3.0-compatible option.",
    "",
    "The app also embeds fonts from egui's epaint_default_fonts crate (Ubuntu-Light under",
    "the Ubuntu Font Licence 1.0; Noto Emoji and the emoji icon font under the SIL Open",
    "Font Licence 1.1); their licence texts are included with that crate below.",
    "",
    "Summary",
    "-------",
]
for p in crates:
    lines.append(f"{p['name']} {p['version']}: {p.get('license') or 'see licence file'}")
lines += ["", "Licence texts", "-------------", ""]
for p in crates:
    d = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(d) if f.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE", "OFL", "UFL")))
    lines.append("=" * 78)
    lines.append(f"{p['name']} {p['version']}  ({p.get('license') or ''})")
    if p.get("repository"):
        lines.append(p["repository"])
    lines.append("=" * 78)
    if not files:
        lines.append("(no licence file shipped in the crate; licence: " + (p.get("license") or "?") + ")")
    for f in files:
        path = os.path.join(d, f)
        if os.path.isdir(path):
            continue
        lines.append(f"--- {f} ---")
        lines.append(open(path, encoding="utf-8", errors="replace").read().rstrip())
        lines.append("")
    # fonts crate keeps its licences in a subfolder
    for sub in ("fonts",):
        sd = os.path.join(d, sub)
        if os.path.isdir(sd):
            for f in sorted(os.listdir(sd)):
                if f.lower().endswith((".txt", ".md")) or "licen" in f.lower():
                    lines.append(f"--- {sub}/{f} ---")
                    lines.append(open(os.path.join(sd, f), encoding="utf-8", errors="replace").read().rstrip())
                    lines.append("")
    lines.append("")
# Crates that ship no licence file (e.g. the egui family) are offered under
# "MIT OR Apache-2.0"; include both texts once for them.
missing = [p for p in crates if not any(f.upper().startswith(("LICENSE", "LICENCE", "COPYING")) for f in os.listdir(os.path.dirname(p["manifest_path"])))]
if missing:
    apache = next((os.path.join(os.path.dirname(p["manifest_path"]), "LICENSE-APACHE") for p in crates
                   if os.path.isfile(os.path.join(os.path.dirname(p["manifest_path"]), "LICENSE-APACHE"))), None)
    lines += ["=" * 78, "Crates without a licence file: " + ", ".join(f"{p['name']} {p['version']}" for p in missing),
              "These are licensed \"MIT OR Apache-2.0\" by their authors (see each crate's repository above).", "=" * 78,
              "--- MIT License ---",
              "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the \"Software\"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:",
              "",
              "The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.",
              "",
              "THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.",
              ""]
    if apache:
        lines += ["--- Apache License 2.0 ---", open(apache, encoding="utf-8", errors="replace").read().rstrip(), ""]
open(out, "w", encoding="utf-8", newline="\n").write("\n".join(lines) + "\n")
print(f"{len(crates)} crates -> {out}")
