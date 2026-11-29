#!/usr/bin/env python3
"""Apply the publisher's configured encryption declaration to a packaged Info.plist."""

import os
from pathlib import Path
import plistlib
import sys


def main(path):
    declaration = os.environ.get("APPLE_USES_NON_EXEMPT_ENCRYPTION", "")
    code = os.environ.get("APPLE_ENCRYPTION_COMPLIANCE_CODE", "")
    if not declaration and not code:
        return
    if declaration not in ("true", "false"):
        sys.exit("APPLE_USES_NON_EXEMPT_ENCRYPTION must be true or false when configured")
    if code and declaration != "true":
        sys.exit("An Apple encryption compliance code requires a non-exempt declaration")

    info = plistlib.loads(path.read_bytes())
    info["ITSAppUsesNonExemptEncryption"] = declaration == "true"
    if code:
        info["ITSEncryptionExportComplianceCode"] = code
    path.write_bytes(plistlib.dumps(info, sort_keys=False))


if __name__ == "__main__":
    main(Path(sys.argv[1]))
