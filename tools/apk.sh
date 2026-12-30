#!/usr/bin/env bash
# Builds the Android app for the version just released and adds it to that
# GitHub release. release.toml runs this last (post_release), with TAG and
# VERSION set; by hand: TAG=v0.7.0 VERSION=0.7.0 tools/apk.sh
#
# An upgrade on a phone must be signed with the key of the app it replaces,
# so the build's certificate is held to tools/apk-cert.sha256 before upload.
set -euo pipefail
: "${TAG:?}" "${VERSION:?}"
cd "$(dirname "$0")/.."
sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
apksigner=$(printf '%s\n' "$sdk"/build-tools/*/apksigner | sort -V | tail -1)

# On this machine: the SDK and the signing key are here, not on the places.
(cd android && LOWPRIO_HERE=1 lowprio ./gradlew --no-daemon --max-workers=4 \
  -Dorg.gradle.jvmargs="-Xmx4g -XX:MaxMetaspaceSize=1g -Dfile.encoding=UTF-8" \
  -Pkotlin.compiler.execution.strategy=in-process assembleRelease)

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
apk=$out/waybill-$VERSION.apk
cp android/app/build/outputs/apk/release/app-release.apk "$apk"
cert=$("$apksigner" verify --print-certs "$apk" | sed -n 's/^Signer #1 certificate SHA-256 digest: //p')
want=$(cat tools/apk-cert.sha256)
if [[ $cert != "$want" ]]; then
  echo "error: the APK is signed by $cert, but installed apps by $want" >&2
  exit 1
fi
gh release upload "$TAG" "$apk" --clobber
echo "Added waybill-$VERSION.apk to $TAG"
