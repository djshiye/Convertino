#!/bin/sh
# The one list of system packages Convertino needs.
#
# README.md, the Makefile and CI all read this file, so they cannot disagree.
#
# Usage: build-aux/deps.sh DISTRO [GROUP...]
#   DISTRO  ubuntu (also Debian and derivatives) or fedora
#   GROUP   build, runtime, test or rpmfusion. Default: build runtime test.
#
# Prints the package names, separated by spaces, for one install command:
#   sudo apt install $(build-aux/deps.sh ubuntu)
#   sudo dnf install $(build-aux/deps.sh fedora)
#
# Set DEPS_HEADLESS=1 for the smaller no-GUI LibreOffice (Ubuntu; CI uses it).
#
# Groups:
#   build      compiler and GTK libraries to build the app
#   runtime    tools the app starts to do the conversions
#   test       extras only `make check` needs (make test photos, validate)
#   rpmfusion  Fedora only: HEVC (HEIC photos) is not in Fedora's own
#              repositories. Needs RPM Fusion Free; see README.md.
#
# Ubuntu 24.04 notes (checked with apt-cache):
#   libheif1 only *suggests* its plugins, so they are named here.
#   libde265 decodes HEIC; dav1d decodes AVIF.
#   x265 and aomenc only make the HEIC and AVIF test photos.
set -eu

if [ $# -lt 1 ]; then
    sed -n '3,/^set -eu/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//' >&2
    exit 2
fi
distro=$1
shift
[ $# -gt 0 ] || set -- build runtime test

# DEPS_HEADLESS=1 picks the smaller "nogui" LibreOffice packages (for CI and
# servers). They conflict with the desktop ones, so desktops leave it unset.
if [ "${DEPS_HEADLESS:-}" = 1 ]; then
    lo_writer=libreoffice-writer-nogui lo_calc=libreoffice-calc-nogui
else
    lo_writer=libreoffice-writer lo_calc=libreoffice-calc
fi

pkgs() {
    case "$distro:$1" in
    ubuntu:build | debian:build)
        echo build-essential pkg-config libgtk-4-dev libadwaita-1-dev ;;
    ubuntu:runtime | debian:runtime)
        echo bubblewrap ffmpeg pandoc poppler-utils \
            "$lo_writer" "$lo_calc" \
            libheif-examples libheif-plugin-libde265 libheif-plugin-dav1d ;;
    ubuntu:test | debian:test)
        echo libheif-plugin-x265 libheif-plugin-aomenc \
            desktop-file-utils appstream ;;
    ubuntu:rpmfusion | debian:rpmfusion)
        : ;;
    fedora:build)
        echo gcc pkgconf-pkg-config gtk4-devel libadwaita-devel ;;
    fedora:runtime)
        echo bubblewrap ffmpeg-free pandoc poppler-utils \
            libreoffice-writer libreoffice-calc libreoffice-headless \
            libheif-tools ;;
    fedora:test)
        echo desktop-file-utils appstream ;;
    fedora:rpmfusion)
        echo libheif-freeworld ;;
    *)
        echo "deps.sh: unknown distro or group '$distro:$1'" >&2
        exit 2 ;;
    esac
}

list=$(for group in "$@"; do pkgs "$group"; done)
# One line, single spaces.
echo $list
