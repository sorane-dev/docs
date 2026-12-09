#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Generate scoped CycloneDX inventories for ibisOffice CI build outputs."""

import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import quote
import xml.etree.ElementTree as ET
import uuid
import zipfile

from bom_payload import file_components, sha256, zip_components
from docs_build import describe, version_for

PLATFORMS = {
    "linux-x64-appimage": ("Linux", "x86_64-unknown-linux-gnu", ("ibis-office-app", "ibis-office-updater", "ibis-appimage"), False),
    "flatpak-x64": ("Linux", "x86_64-unknown-linux-gnu", ("ibis-office-app",), False),
    "flatpak-arm64": ("Linux", "aarch64-unknown-linux-gnu", ("ibis-office-app",), False),
    "macos-arm64": ("macOS", "aarch64-apple-darwin", ("ibis-office-app", "ibis-office-updater"), False),
    "windows-x64": ("Windows", "x86_64-pc-windows-msvc", ("ibis-office-app", "ibis-office-updater"), False),
    "android-arm64": ("Android", "aarch64-linux-android", ("ibis-office-app",), True),
    "ios-arm64": ("iOS", "aarch64-apple-ios", ("ibis-office-app",), True),
    "wasm": ("wasm", "wasm32-unknown-unknown", ("ibis-office-app", "ibis-heic-web", "ibis-ocr-web", "ibis-codec-web", "ibis-c2pa-web", "ibis-asr-web", "ibis-spelling-web", "ibis-wgpu-viewport"), False),
}
PACKAGE = re.compile(r"(\d+)\s*(\S+) v(\S+)(?: \((.*)\))?")


def cargo_graph(target, packages, no_default_features, app_ref):
    command = ["cargo", "tree", "--locked", "--color", "never", "--target", target,
               "--edges", "normal,no-proc-macro", "--prefix", "depth", "--format", "{p}"]
    if no_default_features:
        command.append("--no-default-features")
    for package in packages:
        command.extend(("-p", package))
    tree = subprocess.check_output(command, text=True)
    components, origins, edges = {}, {}, defaultdict(set)
    ancestors = []
    roots = set()
    for line in tree.splitlines():
        if not line.strip():
            continue
        match = PACKAGE.fullmatch(line[:-4] if line.endswith(" (*)") else line)
        if not match:
            raise ValueError(f"unexpected cargo tree line: {line}")
        depth, name, version, origin = match.groups()
        depth = int(depth)
        ref = f"pkg:cargo/{name}@{version}"
        if ref in origins and origins[ref] != origin:
            raise ValueError(f"ambiguous Cargo identity: {ref}")
        origins[ref] = origin
        component = {"type": "library", "bom-ref": ref, "name": name, "version": version}
        if origin is None:
            component["purl"] = ref
        components[ref] = component
        if depth > len(ancestors):
            raise ValueError(f"unexpected Cargo tree depth: {line}")
        del ancestors[depth:]
        if ancestors:
            edges[ancestors[-1]].add(ref)
        else:
            roots.add(name)
            edges[app_ref].add(ref)
        ancestors.append(ref)
    if roots != set(packages):
        raise ValueError(f"unexpected Cargo roots: {sorted(roots)}")
    return components, edges


def inventory(platform, image, components, edges, scope, app_ref):
    label, target, _, _ = PLATFORMS[platform]
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    version = version_for(label)
    build = describe(label)
    return {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {
            "component": {
                "type": "application", "bom-ref": app_ref, "name": f"ibisOffice {platform}",
                "version": version, "hashes": [{"alg": "SHA-256", "content": sha256(image)}],
            },
            "properties": [
                {"name": "ibisOffice:sourceCommit", "value": revision},
                *[{"name": f"ibisOffice:{name}", "value": str(build[key])}
                  for name, key in (("buildNumber", "build_number"), ("buildName", "build_name"))
                  if key in build],
                {"name": "ibisOffice:cargoTarget", "value": target},
                {"name": "ibisOffice:inventoryScope", "value": scope},
            ],
        },
        "components": [components[ref] for ref in sorted(components)],
        "compositions": [{"aggregate": "incomplete"}],
        "dependencies": [
            {"ref": ref, "dependsOn": sorted(edges.get(ref, ()))}
            for ref in sorted([app_ref, *components])
        ],
    }


def add_elf_links(path, source, components, edges):
    with path.open("rb") as stream:
        if stream.read(4) != b"\x7fELF":
            return
    output = subprocess.check_output(
        ["readelf", "-dW", path], text=True, env={**os.environ, "LC_ALL": "C"}
    )
    for line in output.splitlines():
        if "(NEEDED)" not in line:
            continue
        match = re.search(r"Shared library: \[([^\]]+)\]$", line.strip())
        if not match:
            raise ValueError(f"unexpected ELF NEEDED entry: {line}")
        name = match[1]
        ref = f"ibisoffice:elf:needed:{quote(name, safe='')}"
        components[ref] = {
            "type": "library", "bom-ref": ref, "name": name,
            "properties": [{"name": "ibisOffice:evidence", "value": "ELF DT_NEEDED name"}],
        }
        edges[source].add(ref)


def add_payload(appdir, components, edges, namespace):
    for path, component in file_components(appdir, namespace):
        ref = component["bom-ref"]
        if "hashes" in component:
            add_elf_links(path, ref, components, edges)
        components[ref] = component


def add_crypto(platform, components, edges):
    # Capabilities reviewed in source for the selected build.
    # Required direct dependencies detect manifest changes that need review.
    def record(package, required, source, usage, assets, *, oids=None):
        consumers = [ref for ref, component in components.items() if component["name"] == package]
        if not consumers:
            return
        if len(consumers) != 1:
            raise ValueError(f"expected exactly one Cargo component for {package}")
        consumer = consumers[0]
        dependencies = {components[ref]["name"] for ref in edges[consumer]}
        if not set(required) <= dependencies:
            raise ValueError(f"review {package} crypto evidence after Cargo dependency changes")
        if not Path(source).is_file():
            raise ValueError(f"missing crypto evidence source: {source}")
        for name, properties in assets.items():
            ref = f"ibisoffice:crypto:algorithm:{name}"
            crypto_properties = {"assetType": "algorithm", "algorithmProperties": properties}
            if oids and name in oids:
                crypto_properties["oid"] = oids[name]
            asset = components.setdefault(ref, {
                "type": "cryptographic-asset", "bom-ref": ref, "name": name,
                "cryptoProperties": crypto_properties, "properties": [],
            })
            if asset["cryptoProperties"] != crypto_properties:
                raise ValueError(f"conflicting algorithm properties for {name}")
            asset["properties"].extend([
                {"name": "ibisOffice:evidence:source", "value": source},
                {"name": "ibisOffice:evidence:usage", "value": usage},
            ])
            edges[consumer].add(ref)
        return consumer

    aes = {
        f"AES-{bits}-CBC": {
            "primitive": "block-cipher", "mode": "cbc",
            "parameterSetIdentifier": str(bits), "cryptoFunctions": ["encrypt", "decrypt"],
        }
        for bits in (128, 192, 256)
    }
    record("ibis-ooxml", ("aes", "cbc"), "crates/ibis-ooxml/src/encryption.rs",
           "OOXML document encryption/decryption", aes)
    record("ibis-pdf", ("aes", "cbc", "md-5", "sha2"), "crates/ibis-pdf/src/crypt.rs",
           "PDF Standard Security Handler decryption and password/key processing", {
               "AES-128-CBC": aes["AES-128-CBC"],
               "AES-256-CBC": aes["AES-256-CBC"],
               "RC4": {"primitive": "stream-cipher", "cryptoFunctions": ["decrypt"]},
               **{name: {"primitive": "hash", "cryptoFunctions": ["digest"]}
                  for name in ("MD5", "SHA-256", "SHA-384", "SHA-512")},
           })
    record("ibis-pdf", ("cms", "der", "rsa", "p256", "p384", "ml-dsa", "sha2", "x509-cert"),
           "crates/ibis-pdf/src/signature_cms.rs", "PDF detached CMS signature verification", {
               **{f"RSA-PKCS1-v1_5-{digest}": {"primitive": "signature", "cryptoFunctions": ["verify"]}
                  for digest in ("SHA-256", "SHA-384", "SHA-512")},
               **{f"ECDSA-P-{bits}-SHA-{bits}": {
                   "primitive": "signature", "curve": f"P-{bits}", "cryptoFunctions": ["verify"],
               } for bits in (256, 384)},
               "ML-DSA-87": {
                   "primitive": "signature", "parameterSetIdentifier": "87", "cryptoFunctions": ["verify"],
               },
           }, oids={"ML-DSA-87": "2.16.840.1.101.3.4.3.19"})
    record("ibis-pdf", ("sha1", "x509-cert", "x509-ocsp", "rustls-webpki"),
           "crates/ibis-pdf/src/signature_evidence.rs",
           "Offline PDF PKIX, CRL and OCSP verification and RFC 3161 certificate binding", {
               "SHA-1": {"primitive": "hash", "cryptoFunctions": ["digest"]},
               **{name: {"primitive": "hash", "cryptoFunctions": ["digest"]}
                  for name in ("SHA-256", "SHA-384", "SHA-512")},
           })
    record("ibis-ooxml", ("rsa", "sha1", "sha2", "p256", "p384", "x509-cert"),
           "crates/ibis-ooxml/src/signatures.rs", "OOXML XMLDSig SignedInfo signature value verification",
           {
               **{f"RSA-PKCS1-v1_5-{digest}": {"primitive": "signature", "cryptoFunctions": ["verify"]}
                  for digest in ("SHA-1", "SHA-256", "SHA-384", "SHA-512")},
               "RSA-PSS-SHA-256": {
                   "primitive": "signature", "cryptoFunctions": ["verify"],
                   "parameterSetIdentifier": "SHA-256/MGF1-SHA-256/salt-length-32",
               },
               **{f"ECDSA-P-{bits}-SHA-{bits}": {
                   "primitive": "signature", "curve": f"P-{bits}", "cryptoFunctions": ["verify"],
               } for bits in (256, 384)},
           })
    record("ibis-ofd", ("sm2", "sm3"), "crates/ibis-ofd/src/signature.rs",
           "OFD signature value and reference digest verification", {
               "SM2-with-SM3": {"primitive": "signature", "cryptoFunctions": ["verify"]},
               "SM3": {"primitive": "hash", "cryptoFunctions": ["digest"]},
           })

    if platform in ("android-arm64", "ios-arm64", "wasm"):
        return
    updater = record(
        "ibis-office-updater", ("ring",), "crates/ibis-office-updater/src/signed_manifest.rs",
        "Verify the signed desktop update manifest and digest the downloaded artifact",
        {
            "Ed25519": {"primitive": "signature", "cryptoFunctions": ["verify"]},
            "SHA-256": {"primitive": "hash", "cryptoFunctions": ["digest"]},
        },
    )
    if updater is not None:
        transport = "crates/ibis-office-updater/src/update_transport.rs"
        if not Path(transport).is_file():
            raise ValueError(f"missing crypto evidence source: {transport}")
        curl = "ibisoffice:external:desktop-updater:curl"
        components[curl] = {
            "type": "application", "bom-ref": curl, "name": "curl",
            "description": "Host command selected at runtime for desktop updater HTTPS.",
            "properties": [
                {"name": "ibisOffice:evidence:source", "value": transport},
                {"name": "ibisOffice:evidence:usage",
                 "value": "HTTPS-only requests and redirects; certificate verification delegated to curl"},
                {"name": "ibisOffice:evidence:boundary",
                 "value": "Host curl version, TLS backend, negotiated protocol and trust store are runtime-dependent"},
            ],
        }
        edges[updater].add(curl)


def verify_workbook(app, bom, crypto):
    with TemporaryDirectory() as directory:
        workbook = Path(directory) / "inventory.xlsx"
        subprocess.run([str(app.resolve()), "--export", "sbom-table", str(bom.resolve()),
                        "--out-file", str(workbook)], check=True)
        with zipfile.ZipFile(workbook) as archive:
            root = ET.fromstring(archive.read("xl/workbook.xml"))
        sheets = {sheet.attrib["name"] for sheet in root.findall(".//{*}sheet")}
        expected = {"Components"}
        if crypto:
            expected.update(("Cryptographic assets", "Crypto relationships"))
        if not expected <= sheets:
            raise ValueError(f"missing XLSX sheets: {sorted(expected - sheets)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=PLATFORMS)
    parser.add_argument("image", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--appdir", type=Path, help="Linux package payload directory")
    parser.add_argument("--verify-with", type=Path, help="desktop ibisOffice CLI for XLSX smoke test")
    args = parser.parse_args()
    _, target, packages, no_default_features = PLATFORMS[args.platform]
    app_ref = f"ibisoffice:{args.platform}"
    selections = [(package,) for package in packages] if args.platform == "wasm" else [packages]
    components, edges = {}, defaultdict(set)
    for selection in selections:
        found, links = cargo_graph(target, selection, no_default_features, app_ref)
        components.update(found)
        for source, targets in links.items():
            edges[source].update(targets)
    if args.platform == "linux-x64-appimage":
        if args.appdir is None:
            parser.error("--appdir is required for the Linux AppImage")
        if not all((args.appdir / name).is_file() for name in (
            "usr/bin/ibisOffice", "usr/bin/ibisOfficeUpdater",
        )):
            parser.error("expected the extracted AppImage binaries")
        add_elf_links(args.image, app_ref, components, edges)
        add_payload(args.appdir, components, edges, "appimage")
        payload_scope = ("Extracted AppImage files and symlinks, plus direct ELF DT_NEEDED from "
                         "the runtime and payload; host resolution and dlopen are outside scope.")
    elif args.platform.startswith("flatpak-"):
        if args.appdir is None or not (args.appdir / "bin/ibisOffice").is_file():
            parser.error("--appdir must point to the Flatpak build export's files directory")
        add_payload(args.appdir, components, edges, "flatpak")
        payload_scope = "Flatpak application files and ELF DT_NEEDED; Freedesktop runtime inventory is outside scope."
    else:
        payload = zip_components(args.image)
        components.update(payload)
        edges[app_ref].update(payload)
        payload_scope = "ZIP payload entries and symlinks; native system linkage is outside scope."
        if args.platform == "wasm":
            payload_scope = "Generated www/pkg WASM and glue files; deployed Worker and site assets are outside scope."
    scope = "Target Cargo normal dependencies, excluding build/dev dependencies and proc macros. " + payload_scope
    sbom = inventory(args.platform, args.image, components, edges, scope, app_ref)
    add_crypto(args.platform, components, edges)
    cbom = inventory(args.platform, args.image, components, edges, scope +
                     " Reviewed OOXML/PDF encryption, OOXML/PDF/OFD signatures, and desktop updater crypto when present"
                     " in the Cargo graph. Updater evidence describes source capabilities, not release activation.", app_ref)
    args.output.mkdir(parents=True, exist_ok=True)
    build = describe(PLATFORMS[args.platform][0])
    if build:
        name = build["build_name"]
        properties = {p["name"]: p["value"] for p in sbom["metadata"]["properties"]}
        record = {
            **build,
            "platform": args.platform,
            "source_sha": properties["ibisOffice:sourceCommit"],
            "package": args.image.name,
            "sha256": sbom["metadata"]["component"]["hashes"][0]["content"],
        }
        path = args.output / f"{name}-{args.platform}.json"
        path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
            with Path(summary).open("a", encoding="utf-8") as output:
                output.write(f"**{name}** · {args.platform} · `{record['source_sha']}`\n")

    image_hash = sbom["metadata"]["component"]["hashes"][0]["content"]
    for kind, data in (("sbom", sbom), ("cbom", cbom)):
        # actions/attest-sbom requires a CycloneDX serialNumber. Rebuilding a
        # BOM for the same package, target, and kind produces the same UUID.
        package_key = f"https://github.com/sorane-dev/docs/{args.platform}/{kind}/{image_hash}"
        data["serialNumber"] = f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, package_key)}"
        path = args.output / f"{args.platform}.{kind}.cdx.json"
        path.write_text(
            json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        if args.verify_with:
            crypto = any(c["type"] == "cryptographic-asset" for c in data["components"])
            verify_workbook(args.verify_with, path, crypto)


if __name__ == "__main__":
    main()
