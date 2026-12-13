#!/bin/bash

set -eux

apt-get update
apt-get -y --no-install-recommends install software-properties-common
add-apt-repository ppa:fdroid/fdroidserver
apt-get install -y --no-install-recommends \
    bash \
    busybox \
    ca-certificates \
    curl \
    fdroidserver \
    openjdk-21-jre-headless \
    unzip

mkdir -p "${ANDROID_SDK_ROOT}/cmdline-tools"
curl -fsSL \
    "https://dl.google.com/android/repository/commandlinetools-linux_latest.zip" \
    -o /tmp/cmdline-tools.zip
unzip -q /tmp/cmdline-tools.zip -d "${ANDROID_SDK_ROOT}/cmdline-tools"
mv "${ANDROID_SDK_ROOT}/cmdline-tools/cmdline-tools" \
   "${ANDROID_SDK_ROOT}/cmdline-tools/latest"
rm /tmp/cmdline-tools.zip

yes | sdkmanager --licenses >/dev/null
sdkmanager \
    "platform-tools" \
    "platforms;android-${PLATFORM_VERSION}" \
    "build-tools;${BUILD_TOOLS_VERSION}"

mkdir -p \
    /fdroid \
    /fdroid/repo \
    /apks

chmod -R a+rX "${ANDROID_SDK_ROOT}"

apt-get clean
rm -rf \
    /var/lib/apt/lists/* \
    /root/.android \
    /root/.cache \
    /tmp/*

mkdir -p /srv/www
ln -s /fdroid/repo /srv/www/repo
