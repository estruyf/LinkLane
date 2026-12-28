#!/bin/sh
# Prepares a build that macOS hands sign-in windows to (src/sign_in.rs), and
# prints the config to build it with:
#
#   export APPLE_SIGNING_IDENTITY="Developer ID Application: ..."
#   npm run tauri build -- --config "$(src-tauri/macos/sign-in-build.sh)"
#
# Another profile and bundle id, to test with your own Apple account:
#
#   sign-in-build.sh <profile> <bundle id>
#
# macOS only hands them to an app with an application identifier, which needs a
# provisioning profile for its bundle id and signing certificate. Never add
# IsSupported to a build without one: macOS then picks LinkLane for a sign-in,
# never hands it over, and the sign-in hangs.
set -eu

tauri="$(cd "$(dirname "$0")/.." && pwd)"
profile="${1:-$tauri/LinkLane.provisionprofile}"
identifier="${2:-com.eliostruyf.linklane}"
identity="${APPLE_SIGNING_IDENTITY:?Set it to the certificate to sign with}"
out="$tauri/target/sign-in"
rm -rf "$out" && mkdir -p "$out"

cp "$profile" "$out/embedded.provisionprofile"
security cms -D -i "$profile" -o "$out/profile.plist"
plutil -extract Entitlements xml1 -o "$out/entitlements.plist" "$out/profile.plist"
# Allowed by the profile, not used.
plutil -remove keychain-access-groups "$out/entitlements.plist" >/dev/null 2>&1 || true

# With a profile for another app or certificate, macOS refuses to start LinkLane.
app_id="$(/usr/libexec/PlistBuddy -c 'Print :com.apple.application-identifier' "$out/entitlements.plist")"
if [ "${app_id#*.}" != "$identifier" ]; then
  echo "This profile is for ${app_id#*.}, not $identifier." >&2
  exit 1
fi

allowed=""
i=0
while cert="$(plutil -extract "DeveloperCertificates.$i" raw -o - "$out/profile.plist" 2>/dev/null)"; do
  allowed="$allowed $(echo "$cert" | base64 --decode | shasum -a 1 | cut -d ' ' -f 1 | tr a-f A-F)"
  i=$((i + 1))
done
signing="$(security find-identity -v -p codesigning | grep -F -- "$identity" | awk '{print $2}' | sort -u)"
if [ -z "$signing" ]; then
  echo "No valid certificate \"$identity\" to sign with." >&2
  exit 1
fi
for sha1 in $signing; do
  case "$allowed " in
    *" $sha1 "*) ;;
    *)
      echo "$profile isn't made for the certificate \"$identity\" ($sha1)." >&2
      echo "Make a new profile with that certificate at developer.apple.com and replace the file." >&2
      echo "With several certificates of this name, set APPLE_SIGNING_IDENTITY to the SHA-1 of the right one." >&2
      exit 1
      ;;
  esac
done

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
