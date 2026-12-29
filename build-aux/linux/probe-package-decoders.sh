#!/usr/bin/env bash
# Install one built Linux package in a clean container of its distribution, as
# a user would, then probe the playback runtime its dependencies bring with
# probe-playback-decoders.sh:
#
#   deb   Debian, with Recommends, as apt installs by default.
#   rpm   Fedora, with weak dependencies, as dnf installs by default outside a
#         container image, and with the Cisco openh264 repository Fedora enables
#         by default, where the recommended gstreamer1-plugin-openh264 lives.
#   arch  Arch Linux, whose pacman installs only hard dependencies.
#
# The probe's own GStreamer tools are installed afterwards without recommends or
# weak dependencies, so they cannot bring a decoder the package did not. This
# runs as root in a throwaway container: it changes the system it runs on.
#
# BALUN_PROBE_YUM_REPOS_DIR replaces /etc/yum.repos.d, for the policy test only.

set -euo pipefail
set -f
export LC_ALL=C

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
cisco_repo=fedora-cisco-openh264

usage()
{
    echo "Usage: probe-package-decoders.sh deb|rpm|arch PACKAGE" >&2
    exit 2
}

[ "$#" -eq 2 ] || usage
format=$1
package=$2
case "$format" in
    deb|rpm|arch) ;;
    *) usage ;;
esac
if [ ! -f "$package" ] || [ -L "$package" ]; then
    echo "Package is missing or is not a regular file: $package" >&2
    exit 2
fi
# apt and dnf take a local package only by a path, never a bare name.
case "$package" in
    /*) ;;
    *) package="$(pwd -P)/$package" ;;
esac

case "$format" in
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y -o APT::Install-Recommends=true "$package"
        apt-get install -y --no-install-recommends gstreamer1.0-tools
        # Installed packages only: dpkg also knows packages that are merely available.
        dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' 'gstreamer1.0-*' 'libgstreamer*' \
            | awk '$1 == "ii" { print $2, $3 }' || true
        ;;
    rpm)
        repos=${BALUN_PROBE_YUM_REPOS_DIR:-/etc/yum.repos.d}
        if [ ! -f "$repos/$cisco_repo.repo" ]; then
            echo "This Fedora image has no $cisco_repo repository ($repos/$cisco_repo.repo)" >&2
            exit 2
        fi
        dnf install -y --setopt=install_weak_deps=True --setopt="$cisco_repo.enabled=1" "$package"
        # Fedora ships the tools in gstreamer1 itself; ask for them by path in case that moves.
        dnf install -y --setopt=install_weak_deps=False /usr/bin/gst-inspect-1.0 /usr/bin/gst-launch-1.0
        rpm -qa 'gstreamer1*' | sort
        ;;
    arch)
        # Sync and upgrade first: pacman does not support partial upgrades.
        pacman -Syu --noconfirm
        pacman -U --noconfirm "$package"
        # Arch ships the tools in gstreamer itself, which the package depends on.
        pacman -S --noconfirm --needed gstreamer
        pacman -Q | grep -E '^(gstreamer|gst-)' || true
        ;;
esac

exec bash "$script_dir/probe-playback-decoders.sh"
