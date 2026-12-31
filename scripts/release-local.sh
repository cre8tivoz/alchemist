#!/usr/bin/env bash
# Local release builder — replaces the GitHub Actions release workflow.
#
# GitHub runners never build Alchemist (macOS minutes are 10x, Windows 2x —
# both max out the monthly Actions allowance). Everything happens on the
# release Mac; artifacts are pushed to GitHub with the gh CLI.
#
# Usage:
#   scripts/release-local.sh vX.Y.Z            # test, build, package
#   scripts/release-local.sh vX.Y.Z --publish  # + create the GitHub release
#
# Windows installer: not built by this script. NSIS installers cannot be
# produced on macOS without a cross-compile toolchain. If a Windows build is
# needed, run the old NSIS steps on a Windows machine (see git history of
# .github/workflows/release.yml) and attach with:
#   gh release upload vX.Y.Z Alchemist_*_x64-setup.exe

set -euo pipefail

TAG="${1:-}"
PUBLISH="${2:-}"
if [ -z "$TAG" ]; then
  echo "Usage: $0 vX.Y.Z [--publish]"
  exit 1
fi
cd "$(dirname "$0")/.."

echo "==> 1/5 Test gate (frontend + Rust)"
npm test
(cd src-tauri && cargo test)

echo "==> 2/5 Build universal macOS app (ad-hoc signed)"
# The compilers store source paths in the app, which would publish this Mac's
# user name and folders. Replace them with neutral names. When several prefixes
# match, the last one wins, so the general one is first.
REPO_ROOT="$(pwd -P)"
CARGO_DIR="${CARGO_HOME:-$HOME/.cargo}"
SEP=$'\x1f'
(
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~${SEP}--remap-path-prefix=$CARGO_DIR=/cargo${SEP}--remap-path-prefix=$REPO_ROOT=."
  export CC_SHELL_ESCAPED_FLAGS=1
  export CFLAGS="'-ffile-prefix-map=$HOME=~' '-ffile-prefix-map=$CARGO_DIR=/cargo'"
  export CXXFLAGS="$CFLAGS"
  npm run tauri build -- --target universal-apple-darwin --bundles app --ci
)

APP_DIR="src-tauri/target/universal-apple-darwin/release/bundle/macos"
APP_PATH=$(find "$APP_DIR" -maxdepth 1 -name "*.app" -print -quit)
if [ -z "$APP_PATH" ]; then
  echo "ERROR: No .app found in $APP_DIR"
  exit 1
fi
APP_NAME=$(basename "$APP_PATH" .app)
BIN_PATH=$(find "$APP_PATH/Contents/MacOS" -maxdepth 1 -type f -print -quit)
if [ -z "$BIN_PATH" ]; then
  echo "ERROR: No app binary found in $APP_PATH/Contents/MacOS"
  exit 1
fi

echo "==> 3/5 Verify the app is universal"
ARCHS=$(lipo -archs "$BIN_PATH")
echo "App binary architectures: $ARCHS"
for ARCH in arm64 x86_64; do
  if [[ " $ARCHS " != *" $ARCH "* ]]; then
    echo "ERROR: $BIN_PATH is missing $ARCH (found: $ARCHS)"
    exit 1
  fi
done

# Stop if a private path is still in the app.
for PRIVATE in "$HOME" "$REPO_ROOT"; do
  if LC_ALL=C grep -a -q -i -F -- "$PRIVATE" "$BIN_PATH"; then
    echo "ERROR: The app contains a path from this Mac: $PRIVATE"
    exit 1
  fi
done
echo "No paths from this Mac in the app."

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').version")

echo "==> 4/5 Create universal DMG with unlock helper"
STAGING="$(mktemp -d)"
cp -R "$APP_PATH" "$STAGING/${APP_NAME}.app"
ln -s /Applications "$STAGING/Applications"

SCRIPT_PATH="$STAGING/Unlock-${APP_NAME}.command"
cat > "$SCRIPT_PATH" << ENDSCRIPT
#!/bin/bash
xattr -dr com.apple.quarantine /Applications/${APP_NAME}.app 2>/dev/null
echo "Gatekeeper quarantine removed. You can now open ${APP_NAME} from Applications."
open -a "${APP_NAME}" 2>/dev/null
ENDSCRIPT
chmod +x "$SCRIPT_PATH"

RELEASE_DIR="release-assets"
mkdir -p "$RELEASE_DIR"
DMG_NAME="${APP_NAME}_${VERSION}_universal.dmg"
hdiutil create -srcfolder "$STAGING" -volname "$APP_NAME" -fs HFS+ -format UDZO "$RELEASE_DIR/${DMG_NAME}"
rm -rf "$STAGING"

echo "==> 5/5 Checksum"
shasum -a 256 "$RELEASE_DIR/${DMG_NAME}" > "$RELEASE_DIR/alchemist-dmg-sha256.txt"

echo
echo "Done. Artifacts in $RELEASE_DIR/:"
ls -la "$RELEASE_DIR"

if [ "$PUBLISH" = "--publish" ]; then
  echo "==> Publishing $TAG to GitHub"
  git tag -f "$TAG"
  git push origin "refs/tags/$TAG" --force
  gh release create "$TAG" \
    --title "Alchemist $TAG" \
    --notes "## Installation

### macOS 13+ (Apple Silicon and Intel)
1. Download the \`Alchemist_${VERSION}_universal.dmg\` file.
2. Open the DMG and drag the app to **Applications**.
3. In the DMG, double-click **Unlock-Alchemist.command** to remove the Gatekeeper flag.
4. Open Alchemist from Applications.

The macOS build is ad-hoc signed (no Apple Developer account). The unlock script removes the quarantine flag. The same DMG runs on both Apple Silicon and Intel Macs.

Only install from the official [Witch Daddy Labs](https://github.com/cre8tivoz/alchemist) release." \
    "$RELEASE_DIR/${DMG_NAME}" \
    "$RELEASE_DIR/alchemist-dmg-sha256.txt"
  echo "Released $TAG."
else
  echo "Dry run only. Publish with: scripts/release-local.sh $TAG --publish"
fi
