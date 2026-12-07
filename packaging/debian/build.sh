#!/bin/bash
# Build the Debian packages:
#   buckets          the CLI and the MCP server (buckets, buckets-mcp)
#   buckets-desktop  the desktop app
#   buckets-server   the server, with a systemd service
#
# Everything is compiled inside a Debian 12 container (Docker), so the packages
# install on Debian 12+ and Ubuntu 22.04+ whatever system builds them. Packing
# needs only tar, xz and ar. Output: target/deb/*.deb
#
#   packaging/debian/build.sh            # all three
#   ONLY="buckets buckets-server" packaging/debian/build.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
out="${OUT:-$root/target/deb}"
only="${ONLY:-buckets buckets-desktop buckets-server}"
arch=amd64
jobs="${JOBS:-4}"   # DuckDB is C++: keep the parallel link steps within memory
image=buckets-deb-build

version_of() { grep -m1 '^version' "$1" | cut -d'"' -f2; }

docker build --platform linux/amd64 -t "$image" "$here" >/dev/null

# Build as the calling user so target/ stays yours.
run() {
    docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" \
        -v "$root":/src -w /src \
        -e CARGO_HOME=/src/target/deb-cargo -e CARGO_TARGET_DIR=/src/target/deb-build \
        "$image" "$@"
}
mkdir -p "$root/target/deb-cargo" "$out"
want() { [[ " $only " == *" $1 "* ]]; }
if want buckets || want buckets-server; then
    run cargo build --release --locked -j "$jobs" -p buckets -p buckets-mcp -p buckets-server
fi
if want buckets-desktop; then
    run cargo build --release --locked -j "$jobs" \
        --manifest-path buckets-desktop/src-tauri/Cargo.toml --features tauri/custom-protocol
fi
bin="$root/target/deb-build/release"

# pack <name> <version> <pkgroot> <depends> <description...>
pack() {
    local name=$1 version=$2 pkg=$3 depends=$4 summary=$5 long=$6
    local work; work="$(mktemp -d)"
    mkdir -p "$work/control"
    cat > "$work/control/control" <<CONTROL
Package: $name
Version: $version
Architecture: $arch
Maintainer: Buckets <noreply@buckets.invalid>
Installed-Size: $(du -sk "$pkg" | cut -f1)
Depends: $depends
Section: devel
Priority: optional
Homepage: https://github.com/3vilM33pl3/buckets
Description: $summary
$(echo "$long" | sed 's/^/ /')
CONTROL
    for script in postinst prerm postrm conffiles; do
        [ -f "$pkg.$script" ] && install -m755 "$pkg.$script" "$work/control/$script"
    done
    [ -f "$work/control/conffiles" ] && chmod 644 "$work/control/conffiles"
    echo "2.0" > "$work/debian-binary"
    tar --owner=0 --group=0 -C "$work/control" -cJf "$work/control.tar.xz" .
    tar --owner=0 --group=0 -C "$pkg" -cJf "$work/data.tar.xz" .
    local deb="$out/${name}_${version}_${arch}.deb"
    rm -f "$deb"
    (cd "$work" && ar rc "$deb" debian-binary control.tar.xz data.tar.xz)
    rm -rf "$work"
    echo "$deb"
}

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
doc() { install -Dm644 "$root/LICENSE-MIT" "$1/usr/share/doc/$2/copyright"; }

if want buckets; then
    p="$stage/buckets"
    install -Dm755 "$bin/buckets" "$p/usr/bin/buckets"
    install -Dm755 "$bin/buckets-mcp" "$p/usr/bin/buckets-mcp"
    install -d "$p/usr/share/buckets/manual"
    cp -r "$root/docs/manual/." "$p/usr/share/buckets/manual/"
    doc "$p" buckets
    pack buckets "$(version_of "$root/Cargo.toml")" "$p" "libc6, libgcc-s1, libstdc++6" \
        "Version control for game assets, with expectations between buckets" \
        "Buckets keeps versions of game assets in buckets (pipeline stages) and records
what each bucket expects from the others. Works on its own with no setup; share
through a Buckets server. Includes buckets-mcp for AI assistants. Manual:
/usr/share/buckets/manual/index.html"
fi

if want buckets-desktop; then
    p="$stage/buckets-desktop"
    install -Dm755 "$bin/buckets-desktop" "$p/usr/bin/buckets-desktop"
    install -Dm644 "$root/packaging/common/buckets-desktop.desktop" "$p/usr/share/applications/buckets-desktop.desktop"
    install -Dm644 "$root/buckets-desktop/src-tauri/icons/128x128.png" "$p/usr/share/icons/hicolor/128x128/apps/buckets-desktop.png"
    install -Dm644 "$root/buckets-desktop/src-tauri/icons/128x128@2x.png" "$p/usr/share/icons/hicolor/256x256/apps/buckets-desktop.png"
    install -Dm644 "$root/buckets-desktop/src-tauri/icons/32x32.png" "$p/usr/share/icons/hicolor/32x32/apps/buckets-desktop.png"
    doc "$p" buckets-desktop
    pack buckets-desktop "$(version_of "$root/buckets-desktop/src-tauri/Cargo.toml")" "$p" \
        "buckets, libwebkit2gtk-4.1-0, libgtk-3-0, libssl3" \
        "Desktop app for Buckets" \
        "Expectation map, pipeline board and visual texture diffs for Buckets
repositories. Changes are made through the buckets command."
fi

if want buckets-server; then
    p="$stage/buckets-server"
    install -Dm755 "$bin/buckets-server" "$p/usr/bin/buckets-server"
    install -Dm644 "$root/packaging/common/buckets-server.service" "$p/lib/systemd/system/buckets-server.service"
    install -Dm640 "$root/packaging/common/buckets-server.toml" "$p/etc/buckets-server/config.toml"
    doc "$p" buckets-server
    echo "/etc/buckets-server/config.toml" > "$p.conffiles"
    cat > "$p.postinst" <<'POST'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if ! getent passwd buckets >/dev/null; then
        adduser --system --group --home /var/lib/buckets-server --no-create-home buckets
    fi
    install -d -o buckets -g buckets -m 0750 /var/lib/buckets-server
    chgrp buckets /etc/buckets-server/config.toml
    if [ -d /run/systemd/system ]; then
        systemctl daemon-reload
        systemctl enable buckets-server.service >/dev/null
        systemctl restart buckets-server.service || true
    fi
fi
POST
    cat > "$p.prerm" <<'PRE'
#!/bin/sh
set -e
if [ -d /run/systemd/system ] && [ "$1" = remove ]; then
    systemctl stop buckets-server.service || true
    systemctl disable buckets-server.service >/dev/null || true
fi
PRE
    cat > "$p.postrm" <<'POSTRM'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi
# The data in /var/lib/buckets-server is kept; remove it by hand if wanted.
POSTRM
    pack buckets-server "$(version_of "$root/buckets-server/Cargo.toml")" "$p" \
        "libc6, libgcc-s1, libstdc++6, adduser, systemd" \
        "Buckets server: share Buckets repositories between people" \
        "Holds the shared copy of every repository (metadata in DuckDB, file contents
by hash) and is the point everyone syncs through. People sign in through
Authentik; rights come from their groups. Admin pages at /admin."
fi
