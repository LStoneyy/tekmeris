#!/bin/sh
set -eu

# Downloads the pinned Tectonic (LaTeX) and OfficeCLI (.pptx) releases for
# the host's macOS architecture and places them where Tauri's
# `bundle.externalBin` expects sidecar binaries: next to the main
# executable, named "<name>-<rust target triple>".
#
# Idempotent: each placed binary gets a ".source-sha256" sidecar file
# recording the checksum of the upstream asset it was built from; a rerun
# skips the download entirely when that sidecar already matches the
# pinned checksum below.

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
DEST_DIR="$REPO_ROOT/app/src-tauri/binaries"

TECTONIC_VERSION="0.17.0"
OFFICECLI_VERSION="v1.0.165"

ARCH=$(uname -m)
case "$ARCH" in
    arm64)
        RUST_TRIPLE="aarch64-apple-darwin"
        TECTONIC_TRIPLE="aarch64-apple-darwin"
        TECTONIC_SHA="a3f1cac7c5678f01661a92212f58480ae3b0634115d880dbc59e2953ded45667"
        OFFICECLI_ASSET="officecli-mac-arm64"
        OFFICECLI_SHA="060994f5833462a78753145f2b882b30edb5a96c7536ef68a5a3b5deada7d393"
        ;;
    x86_64)
        RUST_TRIPLE="x86_64-apple-darwin"
        TECTONIC_TRIPLE="x86_64-apple-darwin"
        TECTONIC_SHA="7c90ef5b6ddb1eb1937e4337add5237b79338e4b9676459fa91187d24d6cdf80"
        OFFICECLI_ASSET="officecli-mac-x64"
        OFFICECLI_SHA="1cd125de6270b437439a96ecf1ebab9fa3717171ef46f5288c6080b98ec60de4"
        ;;
    *)
        echo "fetch-tools.sh: unsupported architecture: $ARCH" >&2
        exit 1
        ;;
esac

mkdir -p "$DEST_DIR"

verify_sha256() {
    file="$1"
    expected="$2"
    actual=$(shasum -a 256 "$file" | awk '{print $1}')
    if [ "$actual" != "$expected" ]; then
        echo "fetch-tools.sh: checksum mismatch for $file (expected $expected, got $actual)" >&2
        exit 1
    fi
}

# already_current DEST EXPECTED_SHA
already_current() {
    dest="$1"
    expected="$2"
    sidecar="$dest.source-sha256"
    [ -f "$dest" ] && [ -f "$sidecar" ] && [ "$(cat "$sidecar")" = "$expected" ]
}

fetch_tectonic() {
    dest="$DEST_DIR/tectonic-$RUST_TRIPLE"
    if already_current "$dest" "$TECTONIC_SHA"; then
        echo "fetch-tools.sh: tectonic already up to date at $dest"
        return
    fi

    workdir=$(mktemp -d)
    trap 'rm -rf "$workdir"' EXIT

    url="https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%40${TECTONIC_VERSION}/tectonic-${TECTONIC_VERSION}-${TECTONIC_TRIPLE}.tar.gz"
    archive="$workdir/tectonic.tar.gz"
    curl -fsSL -o "$archive" "$url"
    verify_sha256 "$archive" "$TECTONIC_SHA"

    tar -xzf "$archive" -C "$workdir"
    mv "$workdir/tectonic" "$dest"
    chmod +x "$dest"
    echo "$TECTONIC_SHA" >"$dest.source-sha256"

    rm -rf "$workdir"
    trap - EXIT
    echo "fetch-tools.sh: placed $dest"
}

fetch_officecli() {
    dest="$DEST_DIR/officecli-$RUST_TRIPLE"
    if already_current "$dest" "$OFFICECLI_SHA"; then
        echo "fetch-tools.sh: officecli already up to date at $dest"
        return
    fi

    workdir=$(mktemp -d)
    trap 'rm -rf "$workdir"' EXIT

    url="https://github.com/iOfficeAI/OfficeCLI/releases/download/${OFFICECLI_VERSION}/${OFFICECLI_ASSET}"
    downloaded="$workdir/officecli"
    curl -fsSL -o "$downloaded" "$url"
    verify_sha256 "$downloaded" "$OFFICECLI_SHA"

    mv "$downloaded" "$dest"
    chmod +x "$dest"
    echo "$OFFICECLI_SHA" >"$dest.source-sha256"

    rm -rf "$workdir"
    trap - EXIT
    echo "fetch-tools.sh: placed $dest"
}

fetch_tectonic
fetch_officecli
