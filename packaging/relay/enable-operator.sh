#!/usr/bin/env bash
# Install an operator-provided Ed25519 public key on a non-NixOS systemd host.
set -euo pipefail
export LC_ALL=C
account=farcaster-relay-operator
service=/nix/var/nix/profiles/farcaster-relay/bin
[[ $EUID == 0 && $# == 1 && -x "$service/farcaster-relay" ]] || exit 2
key=$(cat -- "$1")
[[ $key =~ ^ssh-ed25519\ [A-Za-z0-9+/]+={0,2}([[:blank:]][^[:cntrl:]]*)?$ ]] || exit 2
ssh-keygen -l -f "$1" >/dev/null
home=/var/lib/$account
rules=/etc/sudoers.d/$account
exec 9>/run/farcaster-relay.lock
flock -x 9
line="restrict,command=\"$service/operator\" $key"
if getent passwd "$account" >/dev/null; then
    [[ -f $rules && $(cat "$home/.ssh/authorized_keys") == "$line" ]] || {
        echo 'Existing operator account differs. Review its key on the server.' >&2; exit 1;
    }
    exit 0
fi
[[ ! -e $rules && ! -e $home ]] || exit 1
work=$(mktemp -d)
created=false
done_setup=false
cleanup() {
    rm -rf -- "$work"
    if $created && ! $done_setup; then
        rm -f -- "$rules" "$home/.ssh/authorized_keys"
        rmdir -- "$home/.ssh" "$home" 2>/dev/null || true
        userdel "$account" || true
    fi
}
trap cleanup EXIT
printf '%s ALL=(root) NOPASSWD: %s/farcaster-relay remote *, %s/farcaster-relay revoke *\n' "$account" "$service" "$service" >"$work/rule"
visudo -c -f "$work/rule" >/dev/null
useradd -M -r -d "$home" -s /bin/sh "$account"
created=true
usermod -p '*' "$account"
install -d -o root -g root -m 0755 "$home" "$home/.ssh"
printf '%s\n' "$line" >"$work/authorized_keys"
install -m 0644 "$work/authorized_keys" "$home/.ssh/authorized_keys"
install -m 0440 "$work/rule" "$rules"
done_setup=true
