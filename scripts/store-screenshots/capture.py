#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Capture and check native app screenshots from repository-generated samples."""

import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import shlex
import shutil
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep

from PIL import Image

from samples import SAMPLES, generate

ROOT = Path(__file__).resolve().parents[2]
APP_ID = "dev.sorane.docs"
IPHONE = ("com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro", (1206, 2622))
IPAD = ("com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-12GB", (2064, 2752))
ANDROID_SIZE = (1080, 1920)


def run(*command, check=True, env=None, stdin=None, binary=False, timeout=120):
    result = subprocess.run(command, check=check, env=env, stdin=stdin,
                            stdout=subprocess.PIPE, text=not binary, timeout=timeout)
    return result.stdout if binary else result.stdout.strip()


def is_document(path, size, heading):
    with Image.open(path) as image:
        image.load()
        if image.format != "PNG" or image.size not in size:
            raise ValueError(f"{path.name}: expected PNG {size}, got {image.format} {image.size}")
    text = run("tesseract", str(path), "stdout", "-l", "eng", "--psm", "11")
    normalized = re.sub(r"[^A-Z]", "", text.upper())
    return heading.replace(" ", "") in normalized


def capture_document(take_picture, image, size, heading, deadline_seconds=75):
    deadline = monotonic() + deadline_seconds
    while True:
        take_picture(image)
        if is_document(image, (size,), heading):
            print(f"Verified {image.name} ({size[0]} × {size[1]})", flush=True)
            return
        if monotonic() >= deadline:
            raise RuntimeError(f"{heading!r} not visible in {image} before timeout")
        sleep(2)


def capture_macos(app, samples, output):
    settings = samples / "config"
    settings.mkdir()
    (settings / "settings.txt").write_text("app.language=ja\n", encoding="utf-8")
    env = {**os.environ, "IBIS_SETTINGS_DIR": str(settings)}
    framing = {".docx": "zoom:175", ".xlsx": "zoom:175,goto:A1", ".pptx": "zoom:fit"}
    for slug, (filename, heading) in SAMPLES.items():
        source = samples / filename
        steps = framing[source.suffix]
        run(str(app), "--export", "ui", "--steps", steps, "--out-dir", str(samples), str(source), env=env)
        snapshot = len(steps.split(","))
        image = samples / f"{source.stem}-ui-{snapshot:02}.png"
        candidate = output / f"{slug}.png"
        shutil.copyfile(image, candidate)
        if not is_document(candidate, ((1280, 800), (2560, 1600)), heading):
            raise RuntimeError(f"{heading!r} not visible in {candidate.name}")
    return {"device": "macOS editor window", "os": run("sw_vers", "-productVersion")}


def simctl(*args, **kwargs):
    return run("xcrun", "simctl", *args, **kwargs)


def capture_ios(platform, app, samples, output):
    model, size = IPHONE if platform == "iphone" else IPAD
    runtimes = json.loads(simctl("list", "runtimes", "available", "-j"))["runtimes"]
    compatible = [
        runtime for runtime in runtimes
        if runtime["isAvailable"] and runtime["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-")
        and any(device["identifier"] == model for device in runtime.get("supportedDeviceTypes", []))
    ]
    if not compatible:
        raise RuntimeError(f"No installed simulator runtime supports {model}")
    runtime = max(compatible, key=lambda item: tuple(map(int, item["version"].split("."))))
    device = simctl("create", f"soraneDocs CI {platform}", model, runtime["identifier"])
    try:
        simctl("boot", device)
        print(simctl("bootstatus", device, "-b", timeout=300), flush=True)
        simctl("install", device, str(app), timeout=300)
        sandbox = Path(simctl("get_app_container", device, APP_ID, "data"))
        documents = sandbox / "Documents"
        documents.mkdir(exist_ok=True)
        # Start the capture after the one-time font offer in this fresh simulator.
        with (app / "Info.plist").open("rb") as file:
            version = plistlib.load(file)["CFBundleShortVersionString"]
        settings = sandbox / "Library" / "StoreScreenshotSettings"
        settings.mkdir(parents=True)
        (settings / "settings.txt").write_text(
            f"app.language=ja\napp.last-started-version={version}\nfont-setup.checked-version-mobile-v2={version}\n",
            encoding="utf-8",
        )
        env = {**os.environ, "SIMCTL_CHILD_IBIS_SETTINGS_DIR": str(settings)}
        launch = ("launch", "--terminate-running-process", device, APP_ID,
                  "-AppleLanguages", "(ja)", "-AppleLocale", "ja_JP")
        # Give SpringBoard time to display its first-launch messages before opening the samples.
        simctl(*launch, env=env)
        try:
            simctl("status_bar", device, "override", "--time", "9:41", "--dataNetwork", "wifi",
                   "--wifiMode", "active", "--wifiBars", "3", "--cellularMode", "active",
                   "--cellularBars", "4", "--batteryState", "discharging", "--batteryLevel", "100",
                   timeout=20)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            print("Simulator status bar override unavailable", flush=True)
        sleep(12)
        for slug, (filename, heading) in SAMPLES.items():
            shutil.copyfile(samples / filename, documents / filename)
            simctl(*launch, env={**env, "SIMCTL_CHILD_IBIS_PREVIEW_DOCUMENT": filename})
            capture_document(lambda image: simctl("io", device, "screenshot", str(image)),
                             output / f"{slug}.png", size, heading)
    finally:
        try:
            simctl("shutdown", device, check=False, timeout=20)
            simctl("delete", device, check=False, timeout=20)
        except subprocess.TimeoutExpired:
            print(f"Simulator cleanup timed out: {device}", flush=True)
    return {"device": model, "os": runtime["version"]}


def adb(*args, **kwargs):
    return run("adb", *args, **kwargs)


def android_shell(*args, **kwargs):
    # adb relays the command through the device shell.
    return adb("shell", shlex.join(args), **kwargs)


def capture_android(app, samples, output):
    adb("install", "-r", str(app))
    android_shell("wm", "size", f"{ANDROID_SIZE[0]}x{ANDROID_SIZE[1]}")
    android_shell("wm", "density", "420")
    android_shell("settings", "put", "system", "accelerometer_rotation", "0")
    android_shell("settings", "put", "system", "user_rotation", "0")
    android_shell("cmd", "uimode", "night", "no")
    android_shell("cmd", "overlay", "enable-exclusive", "--category",
                  "com.android.internal.systemui.navbar.gestural", check=False)
    android_shell("cmd", "locale", "set-app-locales", APP_ID, "--user", "0", "--locales", "ja-JP")
    if "ja-JP" not in android_shell("cmd", "locale", "get-app-locales", APP_ID, "--user", "0"):
        raise RuntimeError("Could not set the Android app locale to ja-JP")
    android_shell("settings", "put", "global", "sysui_demo_allowed", "1")
    for args in [("clock", "hhmm", "0941"), ("battery", "level", "100", "plugged", "false"),
                 ("notifications", "visible", "false")]:
        extras = [value for key, text in zip(args[1::2], args[2::2], strict=True)
                  for value in ("-e", key, text)]
        android_shell("am", "broadcast", "-a", "com.android.systemui.demo",
                      "-e", "command", args[0], *extras)
    android_shell("input", "keyevent", "KEYCODE_WAKEUP")
    android_shell("wm", "dismiss-keyguard")
    activity = ("am", "start", "-W", "-n", f"{APP_ID}/.IbisActivity")
    # Let the regular first-run font offer finish before taking the document shots.
    android_shell(*activity)
    sleep(12)
    sandbox = android_shell("run-as", APP_ID, "pwd")
    for slug, (filename, heading) in SAMPLES.items():
        android_shell("am", "force-stop", APP_ID)
        # Stage the file as the app user, then send the existing ACTION_VIEW intent.
        relative = f"files/{filename}"
        android_shell("run-as", APP_ID, "mkdir", "-p", "files")
        with (samples / filename).open("rb") as file:
            adb("shell", "-T", shlex.join(("run-as", APP_ID, "tee", relative)), stdin=file, binary=True)
        uri = Path(sandbox, relative).as_uri()
        started = android_shell(*activity,
                                "-a", "android.intent.action.VIEW", "-d", uri)
        if "Status: ok" not in started:
            raise RuntimeError(started)

        def screenshot(path):
            path.write_bytes(adb("exec-out", "screencap", "-p", binary=True))

        try:
            capture_document(screenshot, output / f"{slug}.png", ANDROID_SIZE, heading)
        except (RuntimeError, subprocess.SubprocessError):
            log = adb("logcat", "-d", "-t", "1200", "-s", "ibisOffice:*", "AndroidRuntime:E")
            (output / "android-logcat.txt").write_text(log + "\n", encoding="utf-8")
            raise
    return {"device": android_shell("getprop", "ro.product.model"),
            "os": android_shell("getprop", "ro.build.version.release"),
            "abi": android_shell("getprop", "ro.product.cpu.abi")}


def store_png(path):
    with Image.open(path) as image:
        if "A" in image.getbands() and image.getchannel("A").getextrema() != (255, 255):
            raise ValueError(f"{path.name}: capture contains transparent pixels")
        # Both stores require opaque images. Keep the original colors and dimensions.
        rgb = image.convert("RGB")
        profile = image.info.get("icc_profile")
    rgb.save(path, icc_profile=profile)
    return rgb.size


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("macos", "iphone", "ipad", "android"))
    parser.add_argument("app", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    app = args.app.resolve(strict=True)
    # Each invocation owns one artifact. A failure must not leave a partial set.
    output = args.output.resolve()
    if output.exists():
        parser.error(f"output already exists: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=output.parent) as directory:
        samples = Path(directory) / "samples"
        pictures = Path(directory) / "pictures"
        pictures.mkdir()
        generate(samples)
        try:
            if args.platform == "macos":
                info = capture_macos(app, samples, pictures)
            elif args.platform == "android":
                info = capture_android(app, samples, pictures)
            else:
                info = capture_ios(args.platform, app, samples, pictures)
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
            if any(pictures.iterdir()):
                diagnostics = output.with_name("diagnostics-" + output.name)
                pictures.rename(diagnostics)
                print(f"Last captured frames: {diagnostics}", flush=True)
            raise
        commit = run("git", "-C", str(ROOT), "rev-parse", "HEAD")
        (pictures / "capture.json").write_text(json.dumps({
            "commit": commit, "locale": "ja-JP", "platform": args.platform, **info,
            "scenes": {slug + ".png": {"sample": filename, "pixels": store_png(pictures / (slug + ".png"))}
                       for slug, (filename, _) in SAMPLES.items()},
        }, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        pictures.rename(output)


if __name__ == "__main__":
    main()
