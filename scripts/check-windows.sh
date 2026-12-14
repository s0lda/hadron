#!/usr/bin/env bash
# Cross-target Windows MSVC compile check from Linux/WSL.
# Catches #[cfg(windows)] / #[cfg(not(unix))] errors and warnings before push/release
# without needing a Windows host or MSVC C/RC toolchain.
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustup >/dev/null 2>&1; then
    if [ -d "$HOME/.cargo/bin" ]; then
        export PATH="$HOME/.cargo/bin:$PATH"
    fi
fi

if ! command -v rustup >/dev/null 2>&1 || ! command -v cargo >/dev/null 2>&1; then
    echo "Error: cargo/rustup not found on PATH (checked \$HOME/.cargo/bin)." >&2
    exit 1
fi

TARGET="x86_64-pc-windows-msvc"
INSTALLED_TARGETS=$(rustup target list --installed)
if ! grep -Fqx -- "$TARGET" <<< "$INSTALLED_TARGETS"; then
    echo "Error: Rust target '$TARGET' is not installed." >&2
    echo "Install it with: rustup target add $TARGET" >&2
    exit 1
fi

STUB_DIR=$(mktemp -d)
trap 'rm -rf "$STUB_DIR"' EXIT

# C / C++ compiler stub: touches requested object output (-Fo*, /Fo*, -o <file>).
cat <<'EOF' > "$STUB_DIR/cc.sh"
#!/usr/bin/env sh
out=""
next_is_out=0
for arg in "$@"; do
    if [ "$next_is_out" -eq 1 ]; then
        out="$arg"
        next_is_out=0
        continue
    fi
    case "$arg" in
        -o)
            next_is_out=1
            ;;
        -o*)
            out="${arg#-o}"
            ;;
        -Fo*)
            out="${arg#-Fo}"
            ;;
        /Fo*)
            out="${arg#/Fo}"
            ;;
    esac
done
if [ -n "$out" ]; then
    mkdir -p "$(dirname "$out")"
    : > "$out"
fi
exit 0
EOF

# Archiver stub: touches requested static library (-out:*, /out:*, or *.lib/*.a).
cat <<'EOF' > "$STUB_DIR/ar.sh"
#!/usr/bin/env sh
out=""
for arg in "$@"; do
    case "$arg" in
        -out:*|-OUT:*)
            out="${arg#*:}"
            ;;
        /out:*|/OUT:*)
            out="${arg#*:}"
            ;;
        *.lib|*.a)
            out="$arg"
            ;;
    esac
done
if [ -n "$out" ]; then
    mkdir -p "$(dirname "$out")"
    : > "$out"
fi
exit 0
EOF

# Resource compiler stub: identifies as GNU windres for embed-resource and touches output.
cat <<'EOF' > "$STUB_DIR/rc.sh"
#!/usr/bin/env sh
for arg in "$@"; do
    case "$arg" in
        --version|-V)
            echo "GNU windres (GNU Binutils) 2.40"
            exit 0
            ;;
    esac
done
out=""
next_is_out=0
for arg in "$@"; do
    if [ "$next_is_out" -eq 1 ]; then
        out="$arg"
        next_is_out=0
        continue
    fi
    case "$arg" in
        -o|-fo|-Fo|/fo|/Fo)
            next_is_out=1
            ;;
        -o*)
            out="${arg#-o}"
            ;;
        -fo*)
            out="${arg#-fo}"
            ;;
        -Fo*)
            out="${arg#-Fo}"
            ;;
        /fo*)
            out="${arg#/fo}"
            ;;
        /Fo*)
            out="${arg#/Fo}"
            ;;
        *.res|*.lib|*.o)
            out="$arg"
            ;;
    esac
done
if [ -n "$out" ]; then
    mkdir -p "$(dirname "$out")"
    : > "$out"
fi
exit 0
EOF

chmod +x "$STUB_DIR/cc.sh" "$STUB_DIR/ar.sh" "$STUB_DIR/rc.sh"

export CC_x86_64_pc_windows_msvc="$STUB_DIR/cc.sh"
export CXX_x86_64_pc_windows_msvc="$STUB_DIR/cc.sh"
export AR_x86_64_pc_windows_msvc="$STUB_DIR/ar.sh"
export RC_x86_64_pc_windows_msvc="$STUB_DIR/rc.sh"

echo "==> Checking workspace for $TARGET (--all-targets --features gui)..."
cargo check --workspace --target "$TARGET" --all-targets --features gui "$@"
echo "==> Windows MSVC cross-target check passed."
