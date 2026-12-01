#!/usr/bin/env bash
set -euo pipefail

# Keep the SDK and its signing tools on the same verified release.
destination="${1:-target/sparkle}"
mkdir -p "$destination"
curl --fail --location --retry 3 \
  https://github.com/sparkle-project/Sparkle/releases/download/2.10.1/Sparkle-2.10.1.tar.xz \
  --output "$destination/Sparkle.tar.xz"
python3 - "$destination/Sparkle.tar.xz" <<'PY'
import hashlib
import sys
from pathlib import Path

expected = '1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27'
if hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest() != expected:
    sys.exit('Sparkle SDK checksum mismatch')
PY
tar -xJf "$destination/Sparkle.tar.xz" -C "$destination"
