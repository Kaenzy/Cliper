#!/usr/bin/env bash
# Rebuilds the compiled shaders. Only needed after editing one of the .hlsl files.
set -e
cd "$(dirname "$0")"
fxc=$(ls -d "/c/Program Files (x86)/Windows Kits/10/bin/"*/x64/fxc.exe | tail -1)
export MSYS_NO_PATHCONV=1
"$fxc" /nologo /O3 /T vs_4_0 /E vs /Fo vs.cso convert.hlsl >/dev/null
for p in copy scale; do "$fxc" /nologo /O3 /T ps_4_0 /E $p /Fo $p.cso convert.hlsl >/dev/null; done
for t in vs ps; do "$fxc" /nologo /O3 /T ${t}_4_0 /E $t /Fo standin_$t.cso standin.hlsl >/dev/null; done
