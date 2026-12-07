#!/bin/bash
# Build buckets-server_<version>_amd64.deb.
#
# The binary is built inside a Debian 12 container (rust:1-bookworm), so it runs
# on Debian 12+ and Ubuntu 22.04+ whatever system builds the package. A binary
# built on a rolling distribution needs its newer glibc and would not start there.
# BUCKETS_DEB_NATIVE=1 builds with the local toolchain instead (for a server
# with the same or a newer glibc). Packing needs only tar, xz and ar.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
version="$(grep -m1 '^version' "$root/buckets-server/Cargo.toml" | cut -d'"' -f2)"
arch="${ARCH:-amd64}"
out="${OUT:-$root/target/deb}"

if [ "${BUCKETS_DEB_NATIVE:-0}" = 1 ]; then
    cargo build --release --locked -p buckets-server --manifest-path "$root/Cargo.toml"
    binary="$root/target/release/buckets-server"
else
    docker run --rm --platform linux/amd64 \
        -v "$root":/src -w /src \
        -v buckets-deb-cargo:/usr/local/cargo/registry \
        -e CARGO_TARGET_DIR=/src/target/deb-build \
        rust:1-bookworm \
        cargo build --release --locked -p buckets-server -j 4
    binary="$root/target/deb-build/release/buckets-server"
fi
need="$(objdump -T "$binary" | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1)"
echo "buckets-server needs $need"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
pkg="$work/pkg"
install -Dm755 "$binary" "$pkg/usr/bin/buckets-server"
install -Dm644 "$here/buckets-server.service" "$pkg/lib/systemd/system/buckets-server.service"
install -Dm640 "$here/config.toml" "$pkg/etc/buckets-server/config.toml"
install -Dm644 "$root/LICENSE-MIT" "$pkg/usr/share/doc/buckets-server/copyright"

mkdir -p "$work/control"
size="$(du -sk "$pkg" | cut -f1)"
cat > "$work/control/control" <<CONTROL
Package: buckets-server
Version: $version
Architecture: $arch
Maintainer: Buckets <noreply@buckets.invalid>
Installed-Size: $size
Depends: libc6, adduser, systemd
Section: devel
Priority: optional
Homepage: https://github.com/3vilM33pl3/buckets
Description: Buckets server: share Buckets repositories between people
 Holds the shared copy of every repository (metadata in DuckDB, file
 contents by hash) and is the point everyone syncs through. People sign
 in through Authentik; rights come from their groups. Admin pages at /admin.
CONTROL
echo "/etc/buckets-server/config.toml" > "$work/control/conffiles"
cat > "$work/control/postinst" <<'POST'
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
cat > "$work/control/prerm" <<'PRE'
#!/bin/sh
set -e
if [ -d /run/systemd/system ] && [ "$1" = remove ]; then
    systemctl stop buckets-server.service || true
    systemctl disable buckets-server.service >/dev/null || true
fi
PRE
cat > "$work/control/postrm" <<'POSTRM'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi
# The data in /var/lib/buckets-server is kept; remove it by hand if wanted.
POSTRM
chmod 755 "$work/control/postinst" "$work/control/prerm" "$work/control/postrm"

echo "2.0" > "$work/debian-binary"
tar --owner=0 --group=0 -C "$work/control" -cJf "$work/control.tar.xz" .
tar --owner=0 --group=0 -C "$pkg" -cJf "$work/data.tar.xz" .
mkdir -p "$out"
deb="$out/buckets-server_${version}_${arch}.deb"
rm -f "$deb"
(cd "$work" && ar rc "$deb" debian-binary control.tar.xz data.tar.xz)
echo "$deb"
