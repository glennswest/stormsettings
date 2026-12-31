#!/usr/bin/env bash
# The package for StormCOS Lite, from the commit that is checked out:
#
#   deploy/build-rpm.sh OUTDIR
#
# It builds a static program without C, on stormrt, and leaves
# stormsettings-VERSION-RELEASE.x86_64.rpm in OUTDIR. It is not signed: the channel or the image
# build that takes it does that. A later commit's package is newer.
set -euo pipefail
umask 022
(($# == 1)) || { sed -n '2,8s/^# \{0,1\}//p' "$0" >&2; exit 2; }
mkdir -p "$1"
out=$(realpath "$1")
cd "$(dirname "$0")/.."
command -v rpmbuild >/dev/null || sudo -n dnf -y -q install rpm-build
target=x86_64-unknown-linux-gnu
stormrt=$(deploy/stormrt.sh)
# The tests once more, on the library that the program ships with: pages as programs and as Wasm
# components above all. Those of the window (`app`) find its elements by what a release leaves out.
cargo --config "$stormrt/config.toml" test --locked --release --package stormsettings-api --lib --target "$target"
cargo --config "$stormrt/config.toml" test --locked --release --package stormsettings --bins --target "$target" -- --skip app::
cargo --config "$stormrt/config.toml" build --locked --release --package stormsettings --bins --target "$target"
program=${CARGO_TARGET_DIR:-target}/$target/release/stormsettings
"$stormrt/bin/stormrt-ld" check "$program"

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
commit=$(git rev-parse HEAD)
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
release=$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y%m%d%H%M%S).g${commit:0:12}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
stage=$work/stage
install -D -m 755 "$program" "$stage/usr/bin/stormsettings"
install -D -m 644 -t "$stage/usr/share/applications" packaging/org.stormcos.stormsettings.desktop
# Where the packages of other projects put their pages (SET-106).
install -d -m 755 "$stage/usr/share/stormsettings/pages"
install -D -m 644 -t "$stage/usr/share/doc/stormsettings" README.md docs/writing-a-page.md
licences=$stage/usr/share/licenses/stormsettings
install -D -m 644 -t "$licences" LICENSE
python3 deploy/third-party.py "$target" >"$licences/third-party.txt"
{
  printf '%s\nstormrt %s\n\n' "$(printf '=%.0s' {1..78})" "$(<deploy/stormrt.version)"
  cat "$stormrt".src/LICENSE*
} >>"$licences/third-party.txt"
rpmbuild -bb --quiet --target x86_64 --define "_topdir $work/top" --define "_buildhost stormsettings.invalid" \
  --define "use_source_date_epoch_as_buildtime 1" --define "build_mtime_policy clamp_to_source_date_epoch" \
  --define "VERSION $version" --define "RELEASE $release" --define "COMMIT $commit" --define "STAGE $stage" \
  packaging/stormsettings.spec
rpm=$out/stormsettings-$version-$release.x86_64.rpm
install -m 644 "$work/top/RPMS/x86_64/${rpm##*/}" "$rpm"
# No image of Lite has a C library, and this must not bring one.
if rpm -qp --nosignature --requires --recommends "$rpm" | grep -E '^rtld|\.so|^(glibc|libgcc|musl)'; then
  echo "the package asks for a C library" >&2
  exit 1
fi
rpm -qp --nosignature --qf '%{NEVRA} %{VCS}\n' "$rpm"
rpm -qplv --nosignature "$rpm"
(cd "$out" && sha256sum "${rpm##*/}")
