#!/usr/bin/env bash
set -euo pipefail
gh run download "$RUN_ID" --pattern "Taba-*-$TARGET" -D packages
python3 -I scripts/distribution.py --stage packages --tag "$TAG"
(cd out && sha256sum -c -- *.sha256)
