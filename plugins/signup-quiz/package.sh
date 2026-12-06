#!/bin/sh
# Mount-independent names: the package digest is not known until installation.
set -eu
public=$1
out=$2
set -- "$public"/assets/signup-quiz-dxh*.js; test "$#" -eq 1 && test -s "$1"; js=$1
set -- "$public"/assets/signup-quiz_bg-dxh*.wasm; test "$#" -eq 1 && test -s "$1"; wasm=$1
mkdir -p "$out/wasm"
cp "$wasm" "$out/wasm/signup_quiz_bg.wasm"
FROM="/./assets/${wasm##*/}" perl -0777 -pe 's#"\Q$ENV{FROM}\E"#new URL("./signup_quiz_bg.wasm",import.meta.url)#g == 1 or die "unexpected Dioxus WASM bootstrap"' "$js" > "$out/wasm/signup_quiz.js"
cp editor.html "$out/index.html"
