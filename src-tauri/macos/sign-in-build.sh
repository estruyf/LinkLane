#!/bin/sh
# Prepares a build that macOS hands sign-in windows to (src/sign_in.rs), and
# prints the config to build it with:
#
#   npm run tauri build -- --config "$(src-tauri/macos/sign-in-build.sh LinkLane.provisionprofile)"
#
# macOS only hands them to an app with an application identifier, which needs a
# provisioning profile for its bundle id and signing certificate. Never add
# IsSupported to a build without one: macOS then picks LinkLane for a sign-in,
# never hands it over, and the sign-in hangs.
set -eu

profile="$1"
identifier="${2:-com.eliostruyf.linklane}"
out="$(cd "$(dirname "$0")/.." && pwd)/target/sign-in"
rm -rf "$out" && mkdir -p "$out"

cp "$profile" "$out/embedded.provisionprofile"
security cms -D -i "$profile" -o "$out/profile.plist"
plutil -extract Entitlements xml1 -o "$out/entitlements.plist" "$out/profile.plist"
# Allowed by the profile, not used.
plutil -remove keychain-access-groups "$out/entitlements.plist" >/dev/null 2>&1 || true

# With a profile for another app, macOS refuses to start LinkLane.
app_id="$(/usr/libexec/PlistBuddy -c 'Print :com.apple.application-identifier' "$out/entitlements.plist")"
if [ "${app_id#*.}" != "$identifier" ]; then
  echo "This profile is for ${app_id#*.}, not $identifier." >&2
  exit 1
fi

cat > "$out/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>ASWebAuthenticationSessionWebBrowserSupportCapabilities</key>
	<dict>
		<key>IsSupported</key>
		<true/>
	</dict>
</dict>
</plist>
PLIST

# Paths are relative to src-tauri.
cat > "$out/tauri.conf.json" <<'JSON'
{
  "bundle": {
    "macOS": {
      "files": { "embedded.provisionprofile": "./target/sign-in/embedded.provisionprofile" },
      "entitlements": "./target/sign-in/entitlements.plist",
      "infoPlist": "./target/sign-in/Info.plist"
    }
  }
}
JSON
echo "$out/tauri.conf.json"
