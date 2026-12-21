#!/bin/sh
# Build against glibc 2.17 and smoke-test on old and current distributions.
# Adapted from sessionwiki's Linux release build.
# Usage: sh scripts/linux-glibc.sh [--release]
set -eu

target=x86_64-unknown-linux-gnu
profile=debug
case "$#:${1:-}" in
    0:) ;;
    1:--release) profile=release ;;
    *) echo "Usage: $0 [--release]" >&2; exit 2 ;;
esac

python3 -m pip install --quiet cargo-zigbuild==0.24.1 ziglang==0.16.0
if [ "$profile" = release ]; then
    cargo zigbuild --locked --release --target "$target.2.17" --bin muxrift
else
    cargo zigbuild --locked --target "$target.2.17" --bin muxrift
fi
bin="$PWD/target/$target/$profile/muxrift"

for image in centos:7 ubuntu:22.04 debian:bookworm; do
    out=$(docker run --rm -v "$bin:/usr/local/bin/muxrift:ro" "$image" sh -c '
        set -eu
        root=$(mktemp -d)
        trap '\''rm -rf "$root"'\'' 0
        export HOME="$root/home" MUXRIFT_HOME="$root/state"
        export CLAUDE_CONFIG_DIR="$root/claude" CODEX_HOME="$root/codex"
        mkdir -p "$HOME" "$MUXRIFT_HOME" "$CLAUDE_CONFIG_DIR" "$CODEX_HOME"
        muxrift --version
        muxrift --help
        muxrift ls
    ' 2>&1) || {
        printf '%s\n' "$out"
        echo "::error::muxrift failed on $image"
        exit 1
    }
    if printf '%s\n' "$out" | grep -q GLIBC; then
        printf '%s\n' "$out"
        echo "::error::the loader complained on $image"
        exit 1
    fi
    if ! printf '%s\n' "$out" | grep -q '^no live sessions$'; then
        printf '%s\n' "$out"
        echo "::error::the isolated session listing failed on $image"
        exit 1
    fi
    echo "ok: $image"
done
