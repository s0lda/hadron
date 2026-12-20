#!/usr/bin/env bash
set -euo pipefail

# Capture stdout completely before matching so grep never closes the pipe early
# and triggers SIGPIPE / EPIPE on /bin/sh (dash) under `set -euo pipefail`.
assert_output_contains() {
    local desc="$1"
    local needle="$2"
    shift 2
    local out
    out=$("$@")
    if ! grep -Fq -- "$needle" <<< "$out"; then
        echo "FAIL ($desc): expected output to contain '$needle'" >&2
        echo "--- actual output ---" >&2
        printf '%s\n' "$out" >&2
        exit 1
    fi
}

# 1. Syntax check with sh (POSIX compliance)
sh -n install.sh
echo "install.sh syntax check passed"

# 2. Test install.sh help
assert_output_contains "install.sh --help" "Hadron Installer" ./install.sh --help
echo "install.sh --help check passed"

# 3. Test argument parsing & dry run
TMP_TEST_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_TEST_DIR"' EXIT

assert_output_contains \
    "dry-run --version" \
    "Would install Hadron v0.31.1" \
    ./install.sh --dry-run --prefix "$TMP_TEST_DIR/bin" --version 0.31.1
echo "install.sh dry-run with --version check passed"

# Deterministic offline --latest resolution via HADRON_LATEST_URL
assert_output_contains \
    "dry-run --latest with HADRON_LATEST_URL" \
    "Would install Hadron v0.99.0" \
    env HADRON_LATEST_URL="https://github.com/s0lda/hadron/releases/tag/v0.99.0" \
    ./install.sh --dry-run --prefix "$TMP_TEST_DIR/bin" --latest

# Deterministic offline fallback when HADRON_LATEST_URL resolves empty
assert_output_contains \
    "dry-run --latest offline fallback" \
    "Would install Hadron v" \
    env HADRON_LATEST_URL="" \
    ./install.sh --dry-run --prefix "$TMP_TEST_DIR/bin" --latest
echo "install.sh dry-run with --latest check passed"

assert_output_contains \
    "dry-run -b prefix" \
    "Target directory: $TMP_TEST_DIR/bin" \
    ./install.sh --dry-run -b "$TMP_TEST_DIR/bin" --version 0.31.1
echo "install.sh dry-run with -b check passed"

# Multi-iteration dry-run pipe-safety stress check (guards against SIGPIPE/EPIPE flakes)
for _ in $(seq 1 20); do
    dry_out=$(./install.sh --dry-run --prefix "$TMP_TEST_DIR/bin" --version 0.31.1)
    if ! grep -Fq -- "Would install Hadron v0.31.1" <<< "$dry_out" \
        || ! grep -Fq -- "Checksums URL:" <<< "$dry_out"; then
        echo "FAIL (dry-run stress): truncated or unexpected output:" >&2
        printf '%s\n' "$dry_out" >&2
        exit 1
    fi
done
echo "install.sh dry-run 20x pipe-safety stress check passed"

# 4. End-to-end installation test with mock release archive and checksum verification
MOCK_STAGE="$TMP_TEST_DIR/mock_release"
mkdir -p "$MOCK_STAGE"

# Detect host target matching install.sh
OS=$(uname -s)
ARCH=$(uname -m)
if [ "$OS" = "Linux" ]; then
    TARGET="x86_64-unknown-linux-gnu"
elif [ "$OS" = "Darwin" ]; then
    if [ "$ARCH" = "arm64" ] || [ "$ARCH" = "aarch64" ]; then
        TARGET="aarch64-apple-darwin"
    else
        TARGET="x86_64-apple-darwin"
    fi
fi

TARBALL_NAME="hadron-v0.31.1-${TARGET}.tar.gz"

# Create mock binaries and Linux desktop/icon assets
mkdir -p "$MOCK_STAGE/bin_src"
echo "#!/bin/sh" > "$MOCK_STAGE/bin_src/hadron"
echo 'echo "hadron 0.31.1"' >> "$MOCK_STAGE/bin_src/hadron"
echo "#!/bin/sh" > "$MOCK_STAGE/bin_src/hadron-gluon"
echo 'echo "gluon mock"' >> "$MOCK_STAGE/bin_src/hadron-gluon"
echo "#!/bin/sh" > "$MOCK_STAGE/bin_src/hadron-forge-mcp"
echo 'echo "forge mock"' >> "$MOCK_STAGE/bin_src/hadron-forge-mcp"
chmod +x "$MOCK_STAGE"/bin_src/*
cp assets/hadron.svg "$MOCK_STAGE/bin_src/hadron.svg"
cp assets/hadron.desktop "$MOCK_STAGE/bin_src/hadron.desktop"

tar -czf "$MOCK_STAGE/$TARBALL_NAME" -C "$MOCK_STAGE/bin_src" hadron hadron-gluon hadron-forge-mcp hadron.svg hadron.desktop
(cd "$MOCK_STAGE" && sha256sum "$TARBALL_NAME" > SHA256SUMS)

INSTALL_DEST="$TMP_TEST_DIR/installed_bin"
XDG_DATA_DEST="$TMP_TEST_DIR/xdg_data"
XDG_DATA_HOME="$XDG_DATA_DEST" \
HADRON_DOWNLOAD_URL="file://$MOCK_STAGE/$TARBALL_NAME" \
HADRON_CHECKSUMS_URL="file://$MOCK_STAGE/SHA256SUMS" \
./install.sh --version 0.31.1 --prefix "$INSTALL_DEST"

# Verify all 3 binaries were installed and are executable
test -x "$INSTALL_DEST/hadron"
test -x "$INSTALL_DEST/hadron-gluon"
test -x "$INSTALL_DEST/hadron-forge-mcp"
if [ "$OS" = "Linux" ]; then
    test -f "$XDG_DATA_DEST/icons/hicolor/scalable/apps/hadron.svg"
    test -f "$XDG_DATA_DEST/applications/hadron.desktop"
fi
assert_output_contains "installed hadron binary" "hadron 0.31.1" "$INSTALL_DEST/hadron"
echo "install.sh end-to-end install and extraction passed"

# 5. Verify checksum mismatch causes failure
CORRUPT_DEST="$TMP_TEST_DIR/corrupt_bin"
echo "corrupt payload" > "$MOCK_STAGE/corrupt.tar.gz"
if HADRON_DOWNLOAD_URL="file://$MOCK_STAGE/corrupt.tar.gz" \
   HADRON_CHECKSUMS_URL="file://$MOCK_STAGE/SHA256SUMS" \
   ./install.sh --version 0.31.1 --prefix "$CORRUPT_DEST" 2>/dev/null; then
    echo "Expected install.sh to fail on corrupt checksum but it succeeded" >&2
    exit 1
else
    echo "install.sh checksum mismatch rejection passed"
fi

echo "All install.sh tests passed successfully!"
