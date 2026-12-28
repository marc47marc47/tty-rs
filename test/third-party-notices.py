"""Collect pinned dependency provenance and shipped license/copyright texts.

Includes the full lockfile graph conservatively (also build/dev/other OS crates).
No source code, credentials, registry paths or developer paths enter the package.
"""
import json
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys


def collect(destination):
    supplements = Path(__file__).resolve().parent.parent / "assets/dependency-licenses"
    provenance_path = supplements / "provenance.json"
    supplement_list = json.loads(provenance_path.read_text(encoding="utf-8")) if provenance_path.exists() else []
    supplement_index = {(p["name"], p["version"]): p["texts"] for p in supplement_list}
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--features", "webview"],
        encoding="utf-8",
    ))
    destination.mkdir(parents=True, exist_ok=True)
    inventory = []
    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        if package["source"] is None:
            continue
        if not package["license"] and not package["license_file"]:
            raise RuntimeError(f"Missing license declaration: {package['name']}")
        source = Path(package["manifest_path"]).parent
        if not source.is_dir():
            raise RuntimeError("Cargo source paths are unavailable; use native Windows Python on Windows (TTY_RS_PYTHON).")
        target = destination / f"{package['name']}-{package['version']}"
        texts = []
        upstream_texts = []
        for path in source.rglob("*"):
            if not path.is_file():
                continue
            relative = path.relative_to(source)
            name = path.name.upper()
            legal = name.startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE", "OFL", "AUTHORS"))
            font_notice = "fonts" in relative.parts and path.suffix.lower() == ".txt"
            explicit = package["license_file"] and path == source / package["license_file"]
            if not (legal or font_notice or explicit):
                continue
            # Never include executable license helper scripts or binary fonts.
            if path.suffix.lower() in {".rs", ".c", ".h", ".sh", ".py", ".ttf", ".woff", ".woff2"}:
                continue
            output = target / relative
            output.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, output)
            texts.append(relative.as_posix())
        if not texts:
            for record in supplement_index.get((package["name"], package["version"]), []):
                legal_path = supplements / record["file"]
                if hashlib.sha256(legal_path.read_bytes()).hexdigest() != record["sha256"]:
                    raise RuntimeError(f"Supplement hash mismatch: {legal_path}")
                target.mkdir(parents=True, exist_ok=True)
                output = target / legal_path.name
                shutil.copyfile(legal_path, output)
                texts.append(output.name)
                upstream_texts.append(record)
        # Some published crates omit legal text; retain their shipped README and
        # declaration, and report the gap for review instead of inventing a license.
        if not texts:
            for path in source.glob("README*"):
                if path.is_file():
                    target.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(path, target / path.name)
        inventory.append({
            "name": package["name"], "version": package["version"],
            "license": package["license"], "authors": package["authors"],
            "repository": package["repository"], "texts": sorted(texts),
            "upstream_texts": upstream_texts,
            "source": f"https://crates.io/api/v1/crates/{package['name']}/{package['version']}/download",
        })
    (destination / "inventory.json").write_text(json.dumps(inventory, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    lines = ["# Third-party dependency notices", "", "Generated from Cargo.lock. Versions, declared licenses, authors and source-download links are in inventory.json.",
             "The inventory includes unused platforms and development dependencies conservatively. System WebView engines and user-provided system fonts are not redistributed.", ""]
    missing = []
    for p in inventory:
        lines.append(f"- {p['name']} {p['version']}: {p['license']} — {p['source']}")
        if not p["texts"]:
            missing.append(f"{p['name']} {p['version']}")
    lines += ["", "## Published crates without separate license texts", "", *missing, "",
              "These crates declare the license above; inspect their pinned upstream source before making a final distribution-license claim.", ""]
    (destination / "README.md").write_text("\n".join(lines), encoding="utf-8")
    print(f"Collected notices for {len(inventory)} pinned packages; {len(missing)} require upstream text review.")


if __name__ == "__main__":
    collect(Path(sys.argv[1]))
