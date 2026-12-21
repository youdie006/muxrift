#!/bin/sh
# Adapted from swapdex's verified, atomic binary installer.
# curl -fsSL https://raw.githubusercontent.com/youdie006/muxrift/main/install.sh | sh
# Pin a version: ... | sh -s -- v0.1.0
# Override the destination: ... | INSTALL_DIR=/usr/local/bin sh
set -eu

REPO="youdie006/muxrift"
BINDIR="${INSTALL_DIR:-$HOME/.local/bin}"

fail() {
  echo "muxrift: $1" >&2
  echo "muxrift: install another way instead -> cargo install --git https://github.com/youdie006/muxrift" >&2
  exit 1
}

[ "$#" -le 1 ] || fail "usage: install.sh [version]"
os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
  Linux:x86_64 | Linux:amd64) target=x86_64-unknown-linux-gnu ;;
  Darwin:arm64 | Darwin:aarch64) target=aarch64-apple-darwin ;;
  Darwin:x86_64 | Darwin:amd64) target=x86_64-apple-darwin ;;
  *) fail "unsupported platform '$os $arch' (Linux x64 and macOS arm64/x64 only)" ;;
esac

for command in curl tar awk sed mktemp; do
  command -v "$command" >/dev/null 2>&1 || fail "$command is required"
done
if command -v sha256sum >/dev/null 2>&1; then
  hasher=sha256sum
elif command -v shasum >/dev/null 2>&1; then
  hasher=shasum
else
  fail "sha256sum or shasum is required to verify the download"
fi

tag=${1:-}
if [ -z "$tag" ] || [ "$tag" = latest ]; then
  latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' \
    "https://github.com/${REPO}/releases/latest") || fail "could not resolve the latest release"
  tag=${latest##*/}
fi
tag=v${tag#v}
case "$tag" in
  *[!0-9A-Za-z.+-]*) fail "invalid release version '$tag'" ;;
esac
case "$tag" in
  v[0-9]*) ;;
  *) fail "invalid release version '$tag'" ;;
esac
stem="muxrift-${tag}-${target}"
base="https://github.com/${REPO}/releases/download/${tag}"

tmp=$(mktemp -d) || fail "could not create a temporary directory"
stage=""
cleanup() {
  rm -rf "$tmp"
  [ -z "$stage" ] || rm -f "$stage"
}
trap cleanup 0
trap 'exit 1' 1 2 15

echo "muxrift: downloading ${tag} for ${target} ..." >&2
curl -fsSL "${base}/${stem}.tar.gz" -o "${tmp}/muxrift.tar.gz" || fail "download failed"
curl -fsSL "${base}/${stem}.tar.gz.sha256" -o "${tmp}/muxrift.sha256" \
  || fail "checksum file download failed"
[ -s "${tmp}/muxrift.sha256" ] || fail "checksum file was empty or missing"
want=$(awk 'NR == 1 { print tolower($1); exit }' "${tmp}/muxrift.sha256") \
  || fail "could not read the checksum file"
[ "${#want}" -eq 64 ] || fail "checksum file did not contain a valid SHA-256"
case "$want" in
  *[!0-9a-f]*) fail "checksum file did not contain a valid SHA-256" ;;
esac

if [ "$hasher" = sha256sum ]; then
  sum_output=$(sha256sum "${tmp}/muxrift.tar.gz") || fail "sha256sum could not verify the download"
else
  sum_output=$(shasum -a 256 "${tmp}/muxrift.tar.gz") || fail "shasum could not verify the download"
fi
got=$(printf '%s\n' "$sum_output" | awk 'NR == 1 { print tolower($1); exit }') \
  || fail "could not read the calculated checksum"
[ "${#got}" -eq 64 ] || fail "$hasher returned an invalid SHA-256"
case "$got" in
  *[!0-9a-f]*) fail "$hasher returned an invalid SHA-256" ;;
esac
[ "$want" = "$got" ] || fail "checksum mismatch (expected $want, got $got)"

tar -xzf "${tmp}/muxrift.tar.gz" -C "$tmp" || fail "extraction failed"
binary="${tmp}/${stem}/muxrift"
[ -f "$binary" ] || fail "the archive did not contain the binary"
mkdir -p "$BINDIR" || fail "could not create the install directory"
destination="${BINDIR}/muxrift"
if [ "${MUXRIFT_FORCE:-}" != 1 ]; then
  if [ -L "$destination" ]; then
    fail "install destination '$destination' is a symlink; remove it or set MUXRIFT_FORCE=1"
  elif [ -e "$destination" ]; then
    prior_version=$("$destination" --version </dev/null 2>/dev/null) || prior_version=""
    case "$prior_version" in
      "muxrift "*) ;;
      *) fail "install destination '$destination' is not a muxrift binary; remove it or set MUXRIFT_FORCE=1" ;;
    esac
  fi
fi
[ -L "$destination" ] || [ ! -d "$destination" ] \
  || fail "install destination '$destination' is a directory"
stage=$(mktemp "${BINDIR}/.muxrift.XXXXXX") \
  || fail "could not create a staging file in the install directory"
if command -v install >/dev/null 2>&1 && install -m 0755 "$binary" "$stage" 2>/dev/null; then
  :
else
  cp "$binary" "$stage" || fail "could not stage the downloaded binary"
  chmod 0755 "$stage" || fail "could not make the staged binary executable"
fi
version=$("$stage" --version </dev/null 2>/dev/null) \
  || fail "downloaded binary could not run --version; the prior install was kept"
[ "$version" = "muxrift ${tag#v}" ] \
  || fail "downloaded binary returned the wrong version; the prior install was kept"
# Unlink forced dev links only after verification, including links to directories.
if [ -L "$destination" ]; then
  rm -f "$destination" || fail "could not remove the symlink at '$destination'"
fi
mv -f "$stage" "$destination" || fail "could not replace the installed binary"
stage=""

echo "muxrift: installed to $destination" >&2
case ":${PATH}:" in
  *":${BINDIR}:"*) ;;
  *)
    quoted_bindir=$(printf '%s' "$BINDIR" | sed "s/'/'\\\\''/g")
    printf '%s\n' \
      "muxrift: add it to your PATH -> export PATH='${quoted_bindir}':\"\$PATH\"" >&2
    ;;
esac
printf '%s\n' "$version"
