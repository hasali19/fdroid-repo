#!/bin/bash

set -eux

apt-get update
apt-get -y --no-install-recommends install software-properties-common
add-apt-repository ppa:fdroid/fdroidserver
apt-get install -y --no-install-recommends \
    bash \
    busybox \
    ca-certificates \
    fdroidserver

mkdir -p \
    /fdroid \
    /fdroid/repo

apt-get clean
rm -rf \
    /var/lib/apt/lists/* \
    /root/.cache \
    /tmp/*

mkdir -p /srv/www
ln -s /fdroid/repo /srv/www/repo
