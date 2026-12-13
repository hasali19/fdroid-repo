FROM ubuntu:26.04

ENV DEBIAN_FRONTEND=noninteractive

# Repository configuration
ENV FDROID_REPO_NAME="F-Droid Repository" \
    FDROID_REPO_ICON="fdroid.svg" \
    FDROID_REPO_DESCRIPTION="Application repository for Android devices, powered by F-Droid." \
    FDROID_REPO_URL="http://localhost" \
    ANDROID_HOME=/opt/android-sdk \
    ANDROID_SDK_ROOT=/opt/android-sdk \
    PATH="/opt/android-sdk/cmdline-tools/latest/bin:/opt/android-sdk/platform-tools:${PATH}"

# Android SDK versions
ARG BUILD_TOOLS_VERSION=36.0.0
ARG PLATFORM_VERSION=36

RUN --mount=type=bind,source=setup.sh,target=/setup.sh \
    bash /setup.sh

VOLUME ["/fdroid", "/apks"]

WORKDIR /fdroid

EXPOSE 8080

COPY --chmod=755 run.py /usr/local/bin/run.py

CMD ["/usr/local/bin/run.py"]
