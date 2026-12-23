#!/usr/bin/env bash
# Builds the FlynnOS TV app with the Android SDK's own tools only (aapt2,
# javac, d8, zipalign): no Gradle, no plugins, nothing downloaded.
# Out: build/flynnos-tv-unsigned.apk, aligned, to be signed by apksigner on
# the machine that keeps the signing key (ARCADE). Needs ANDROID_HOME and a JDK.
# The API 25 check (below) also needs the API 25 platform: the workflow
# downloads it and checks its android.jar against a pinned SHA-256. In CI the
# check is required; on a laptop it runs when API_CHECK_JAR is set.
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:?set ANDROID_HOME}"
# Pinned so a new runner image cannot change the app quietly; bump on purpose.
bt="$sdk/build-tools/37.0.0"
platform="$sdk/platforms/android-36"
[ -x "$bt/aapt2" ] || { echo "build-tools 37.0.0 missing: install it or bump the pin" >&2; exit 1; }
[ -f "$platform/android.jar" ] || { echo "platform android-36 missing: install it or bump the pin" >&2; exit 1; }
jar="$platform/android.jar"
version_code="${VERSION_CODE:-1}"
echo "build-tools: $bt"; echo "platform: $platform"

rm -rf build; mkdir -p build/gen build/classes build/dex
"$bt/aapt2" compile --dir res -o build/res.zip
"$bt/aapt2" link -I "$jar" --manifest AndroidManifest.xml -o build/app.apk build/res.zip \
  --java build/gen --min-sdk-version 25 --target-sdk-version 30 \
  --version-code "$version_code" --version-name "0.1.$version_code"
javac -Xlint:all -Werror -Xlint:-options -source 11 -target 11 -classpath "$jar" -d build/classes \
  $(find src build/gen -name '*.java')
# The API check (API_CHECK_JAR: android.jar of API 25, Fire OS 6): NewApi.java,
# the one file allowed newer calls, is built against the full platform; every
# other file must then build against API 25 alone.
if [ -n "${CI:-}" ] && [ -z "${API_CHECK_JAR:-}" ]; then
  echo "API_CHECK_JAR is not set: CI builds always run the API 25 check" >&2; exit 1
fi
if [ -n "${API_CHECK_JAR:-}" ]; then
  [ -f "$API_CHECK_JAR" ] || { echo "API_CHECK_JAR not found: $API_CHECK_JAR" >&2; exit 1; }
  mkdir -p build/api/new build/api/old
  javac -Xlint:none -source 11 -target 11 -classpath "$jar" -sourcepath src -implicit:none -d build/api/new \
    src/com/flynnos/tv/NewApi.java
  # The API 25 jar as the boot class path, so Java library calls newer than
  # API 25 (String.isBlank, List.of) fail too, not only Android ones. API 25
  # has no java.lang.invoke, which javac wants for lambdas (d8 rewrites them),
  # so api-stubs/ stands in for just those classes, for this check only.
  mkdir -p build/api/stubs
  javac -Xlint:none -source 8 -target 8 -bootclasspath "$API_CHECK_JAR" -d build/api/stubs \
    $(find api-stubs -name '*.java')
  javac -Xlint:none -source 8 -target 8 -bootclasspath "$API_CHECK_JAR:build/api/stubs" -classpath build/api/new -d build/api/old \
    $(find src build/gen -name '*.java' ! -path src/com/flynnos/tv/NewApi.java)
  echo "API check: everything but NewApi.java builds against API 25"
fi
# The parts that need no Android are tested here, on the build's own Java.
javac -Xlint:all -Werror -d build/test src/com/flynnos/tv/PageGate.java test/com/flynnos/tv/PageGateTest.java
java -cp build/test com.flynnos.tv.PageGateTest
"$bt/d8" --release --min-api 25 --lib "$jar" --output build/dex $(find build/classes -name '*.class')
(cd build/dex && zip -q -X ../app.apk classes.dex)
"$bt/zipalign" -f -p 4 build/app.apk build/flynnos-tv-unsigned.apk
rm build/app.apk
ls -l build/flynnos-tv-unsigned.apk
