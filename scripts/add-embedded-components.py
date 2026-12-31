"""Add the native DLL and font files embedded in the Windows executable."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tomllib


def component(name, kind, version, sha256, license_id, url):
    return {
        "bom-ref": f"paymerge-embedded:{name}",
        "type": kind,
        "name": name,
        "version": version,
        "scope": "required",
        "hashes": [{"alg": "SHA-256", "content": sha256}],
        "licenses": [{"license": {"id": license_id}}],
        "externalReferences": [{"type": "distribution", "url": url}],
    }


source, output = map(Path, sys.argv[1:])
bom = json.loads(source.read_text(encoding="utf-8"))
project = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]
application = bom["metadata"]["component"]
if (application["name"], application["version"]) != (project["name"], project["version"]):
    raise SystemExit("The SBOM does not identify this release.")
# Cargo identifies a path dependency with its absolute build-machine URL.
# Give the project and its binary/library targets stable public references.
project_url = f"pkg:github/zhangstudylife/paymerge-pdf@v{project['version']}"
references = {}
for target in [application, *application.get("components", [])]:
    source_path = target["purl"].partition("#")[2]
    public_id = project_url + (f"#{source_path}" if source_path else "")
    references[target["bom-ref"]] = public_id
    target["bom-ref"] = target["purl"] = public_id
for dependency in bom["dependencies"]:
    dependency["ref"] = references.get(dependency["ref"], dependency["ref"])
    if "dependsOn" in dependency:
        dependency["dependsOn"] = [references.get(ref, ref) for ref in dependency["dependsOn"]]
font = json.loads(Path("assets/font-source.json").read_text(encoding="utf-8"))
ink = json.loads(Path("assets/ink-font-source.json").read_text(encoding="utf-8"))
pdfium = os.environ["PAYMERGE_PDFIUM_VERSION"]
embedded = [
    component(
        "PDFium", "library", pdfium, Path(".cache/bundle/pdfium.sha256").read_text().strip(),
        "BSD-3-Clause", f"https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium/{pdfium}",
    ),
    component(
        "PayMerge Ink", "file", ink["revision"], ink["output_sha256"], "OFL-1.1",
        f"{ink['repository']}/blob/{ink['revision']}/{ink['source']}",
    ),
]
for name, filename in [("PayMerge Sans", "font.ttf"), ("PayMerge Han", "han.ttf")]:
    digest = hashlib.sha256((Path(".cache/bundle") / filename).read_bytes()).hexdigest()
    embedded.append(component(
        name, "file", font["revision"], digest, "OFL-1.1",
        f"{font['repository']}/blob/{font['revision']}/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf",
    ))
bom["components"].extend(embedded)
root = next(dependency for dependency in bom["dependencies"] if dependency["ref"] == application["bom-ref"])
for item in embedded:
    root["dependsOn"].append(item["bom-ref"])
    bom["dependencies"].append({"ref": item["bom-ref"], "dependsOn": []})
encoded = json.dumps(bom, indent=2, ensure_ascii=False) + "\n"
if "file:///" in encoded:
    raise SystemExit("The SBOM contains a local build path.")
output.write_text(encoded, encoding="utf-8")
