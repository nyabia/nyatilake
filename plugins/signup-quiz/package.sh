#!/bin/sh
# Mount-independent names: the package digest is not known until installation.
set -eu
public=$1
out=$2
# Incremental builds may retain older hashed assets. Follow only this build's entry.
js_name=$(perl -0777 -ne 'my @m = /<script\b[^>]*\bsrc="\/\.\/assets\/(signup-quiz-dxh[0-9a-f]+\.js)"/g; @m == 1 or die "unexpected Dioxus entry"; print $m[0]' "$public/index.html")
js="$public/assets/$js_name"; test -s "$js"
wasm_name=$(perl -0777 -ne 'my @m = /"\/\.\/assets\/(signup-quiz_bg-dxh[0-9a-f]+\.wasm)"/g; @m == 1 or die "unexpected Dioxus module"; print $m[0]' "$js")
wasm="$public/assets/$wasm_name"; test -s "$wasm"
# Dioxus writes configured Tailwind output relative to the package root.
set -- assets/tailwind.css; test "$#" -eq 1 && test -s "$1"; css=$1
mkdir -p "$out/wasm"
cp "$wasm" "$out/wasm/signup_quiz_bg.wasm"
cp "$css" "$out/tailwind.css"
cp assets/editor.css "$out/editor.css"
FROM="/./assets/${wasm##*/}" perl -0777 -pe 's#"\Q$ENV{FROM}\E"#new URL("./signup_quiz_bg.wasm",import.meta.url)#g == 1 or die "unexpected Dioxus WASM bootstrap"' "$js" > "$out/wasm/signup_quiz.js"
cp editor.html "$out/index.html"
