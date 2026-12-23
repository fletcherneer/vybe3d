#!/usr/bin/env bash
# Decompile specific addresses in an already-imported program.
# Usage: re/ghidra/decompile_at.sh "<program name, e.g. Bryce 3D.exe>" <outfile> <hexaddr>...
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
GHIDRA="${GHIDRA_HOME:-$(ls -d "$HOME"/tools/ghidra_*_PUBLIC | tail -1)}"
export JAVA_HOME="${JAVA_HOME:-$(ls -d "$HOME"/tools/jdk-25* | tail -1)}"
export PATH="$JAVA_HOME/bin:$PATH"
prog="$1"; out="$(realpath -m "$2")"; shift 2
"$GHIDRA/support/analyzeHeadless" "$ROOT/re/ghidra/projects" bryce3d -process "$prog" -noanalysis \
  -scriptPath "$ROOT/re/ghidra" -postScript DecompileAt.java "$out" "$@" 2>&1 | grep -E "ERROR" || true
