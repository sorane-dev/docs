#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Verify Rust <-> Java JNI contract parity between gpui-android and IbisActivity.java.

Checks:
1. Every `NativeMethod { name: "...", sig: "..." }` registered in
   `crates/gpui-android/src/jni_bridge.rs` has a matching `native` declaration
   in `apps/android/src/dev/sorane/docs/IbisActivity.java` with identical JNI
   descriptor (parameter types and return type).
2. Every `env.call_method(activity, "<name>", "<sig>", ...)` call in
   `jni_bridge.rs` resolves to a declared Java method in `IbisActivity.java`,
   except entries explicitly listed in `ALLOWED_MISSING_CALL_METHODS`. Fails on
   both newly missing methods and stale allowlist entries.
"""

from __future__ import annotations

import pathlib
import re
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
JNI_BRIDGE = REPO_ROOT / "crates/gpui-android/src/jni_bridge.rs"
IBIS_ACTIVITY = REPO_ROOT / "apps/android/src/dev/sorane/docs/IbisActivity.java"

# Known upstream-optional Rust -> Java call_method targets not yet implemented
# in the forked IbisActivity.java (non-fatal because with_env catches errors).
ALLOWED_MISSING_CALL_METHODS: set[str] = {
    "hideSplash",
    "moveToBack",
    "openSettingsScreen",
    "originalPlace",
    "pickImageFileForOpen",
    "pickPhotoForOpen",
    "setEdgeColors",
    "setFullScreen",
    "setInputType",
}

JAVA_TYPE_TO_JNI: dict[str, str] = {
    "void": "V",
    "boolean": "Z",
    "byte": "B",
    "char": "C",
    "short": "S",
    "int": "I",
    "long": "J",
    "float": "F",
    "double": "D",
    "String": "Ljava/lang/String;",
    "java.lang.String": "Ljava/lang/String;",
    "Object": "Ljava/lang/Object;",
    "java.lang.Object": "Ljava/lang/Object;",
}


def java_type_to_jni(java_type: str) -> str:
    t = java_type.strip()
    arrays = ""
    while t.endswith("[]"):
        arrays += "["
        t = t[:-2].strip()
    if t in JAVA_TYPE_TO_JNI:
        return arrays + JAVA_TYPE_TO_JNI[t]
    return arrays + f"L{t.replace('.', '/')};"


def params_to_jni_sig(params_src: str, return_type: str) -> str:
    params_src = params_src.strip()
    if not params_src:
        return f"(){java_type_to_jni(return_type)}"
    descriptors = []
    for part in params_src.split(","):
        tokens = part.strip().split()
        # Strip modifiers/annotations like final
        tokens = [tok for tok in tokens if tok != "final" and not tok.startswith("@")]
        if len(tokens) < 2:
            raise ValueError(f"Unparseable Java parameter: {part!r}")
        descriptors.append(java_type_to_jni(" ".join(tokens[:-1])))
    return f"({''.join(descriptors)}){java_type_to_jni(return_type)}"


def parse_rust_native_methods(src: str) -> dict[str, str]:
    pattern = re.compile(
        r'NativeMethod\s*\{\s*name:\s*"([^"]+)"\.into\(\),\s*sig:\s*"([^"]+)"\.into\(\)',
        re.DOTALL,
    )
    methods: dict[str, str] = {}
    for m in pattern.finditer(src):
        methods[m.group(1)] = m.group(2)
    return methods


def parse_rust_call_methods(src: str) -> set[str]:
    pattern = re.compile(r'\.call_method\s*\(\s*[^,]+,\s*"([^"]+)"', re.DOTALL)
    return {m.group(1) for m in pattern.finditer(src)}


def strip_java_comments(src: str) -> str:
    # Preserve string and char literals so URLs like "https://..." are not truncated.
    pattern = re.compile(
        r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|/\*.*?\*/|//[^\n]*',
        re.DOTALL,
    )
    return pattern.sub(
        lambda m: "" if m.group(0).startswith(("//", "/*")) else m.group(0),
        src,
    )


def parse_java_native_methods(src: str) -> dict[str, str]:
    pattern = re.compile(
        r"\bnative\s+([\w.<>\[\]]+)\s+(\w+)\s*\(([^)]*)\)\s*;",
        re.DOTALL,
    )
    methods: dict[str, str] = {}
    for m in pattern.finditer(src):
        ret, name, params = m.group(1), m.group(2), m.group(3)
        methods[name] = params_to_jni_sig(params, ret)
    return methods


def parse_java_all_method_names(src: str) -> set[str]:
    pattern = re.compile(
        r"\b(?:public|private|protected|static|final|synchronized|native|\s)+"
        r"([\w.<>\[\]]+)\s+(\w+)\s*\([^)]*\)\s*(?:\{|;|throws\b)",
        re.DOTALL,
    )
    keywords = {"if", "for", "while", "switch", "catch", "new", "return", "super", "this"}
    return {m.group(2) for m in pattern.finditer(src) if m.group(2) not in keywords}


def main() -> int:
    rust_src = JNI_BRIDGE.read_text(encoding="utf-8")
    java_src = strip_java_comments(IBIS_ACTIVITY.read_text(encoding="utf-8"))

    rust_natives = parse_rust_native_methods(rust_src)
    java_natives = parse_java_native_methods(java_src)
    if not rust_natives:
        print("ERROR: failed to parse any NativeMethod entries from jni_bridge.rs", file=sys.stderr)
        return 1

    errors: list[str] = []

    for name, sig in sorted(rust_natives.items()):
        if name not in java_natives:
            errors.append(f"MISSING native declaration in IbisActivity.java: {name} {sig}")
        elif java_natives[name] != sig:
            errors.append(
                f"SIGNATURE MISMATCH for {name}: Rust={sig} Java={java_natives[name]}"
            )

    for name in sorted(java_natives.keys() - rust_natives.keys()):
        errors.append(f"EXTRA native declaration in IbisActivity.java not registered in Rust: {name}")

    rust_calls = parse_rust_call_methods(rust_src)
    java_methods = parse_java_all_method_names(java_src)
    missing_calls = rust_calls - java_methods

    unexpected_missing = sorted(missing_calls - ALLOWED_MISSING_CALL_METHODS)
    stale_allowlist = sorted(ALLOWED_MISSING_CALL_METHODS - missing_calls)

    for name in unexpected_missing:
        errors.append(f"NEW MISSING Java method called from jni_bridge.rs: {name}")
    for name in stale_allowlist:
        errors.append(
            f"STALE ALLOWED_MISSING_CALL_METHODS entry (now exists or unused): {name}"
        )

    if errors:
        print("Android JNI contract check FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"OK: {len(rust_natives)} native methods matched, "
        f"{len(rust_calls)} call_method targets verified "
        f"({len(ALLOWED_MISSING_CALL_METHODS)} allowlisted upstream-optional)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
