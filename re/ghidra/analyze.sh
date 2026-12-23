#!/usr/bin/env bash
# Headless Ghidra import + auto-analysis of the extracted Bryce 3D binaries.
# Usage: re/ghidra/analyze.sh [binary...]   (defaults to the exe and Axiom/amber DLLs)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
GHIDRA="${GHIDRA_HOME:-$(ls -d "$HOME"/tools/ghidra_*_PUBLIC | tail -1)}"
export JAVA_HOME="${JAVA_HOME:-$(ls -d "$HOME"/tools/jdk-25* | tail -1)}"
export PATH="$JAVA_HOME/bin:$PATH"
PROJ="$ROOT/re/ghidra/projects"
mkdir -p "$PROJ"
if [ $# -eq 0 ]; then
  set -- "$ROOT/re/extracted/prog/Bryce 3D.exe" "$ROOT/re/extracted/prog/Axiom.dll" \
         "$ROOT/re/extracted/prog/amberkrn.dll"
fi
for bin in "$@"; do
  "$GHIDRA/support/analyzeHeadless" "$PROJ" bryce3d -import "$bin" -overwrite \
    -scriptPath "$ROOT/re/ghidra" -postScript ExportDecompiled.java "$ROOT/re/ghidra/out" 2>&1 | grep -E 'INFO  (REPORT|ANALYZING)|ERROR|Exported' || true
done
