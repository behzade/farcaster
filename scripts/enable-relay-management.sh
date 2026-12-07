#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }
export LC_ALL=C
[[ $EUID -eq 0 ]] || fail 'Run as root or through sudo.'
[[ $# -eq 2 ]] || fail 'Usage: enable-relay-management.sh INSTALLER_PATH SSH_ED25519_PUBLIC_KEY'
[[ -r $1 && -f $1 && ! -L $1 ]] || fail 'Supply the bundled relay installer file.'
[[ $2 =~ ^ssh-ed25519\ [A-Za-z0-9+/]{68}$ ]] || fail 'Supply an Ed25519 public key without its comment.'

account=farcaster-relay-admin
home=/var/lib/$account
lib=/usr/local/lib/farcaster-relay
sudoers=/etc/sudoers.d/$account
[[ -x $lib/iroh-relay-1.5.0 && -f /etc/farcaster-relay/relay.toml ]] || fail 'Set up the relay first.'
if getent passwd "$account" >/dev/null || [[ -e $home || -e $sudoers ]]; then
    fail 'Relay management already exists. Review the existing account before changing its key.'
fi
for command in /usr/sbin/visudo /usr/bin/sudo ssh-keygen useradd userdel; do
    command -v "$command" >/dev/null || fail "Required command missing: $command"
done

work=$(mktemp -d)
created_user=false
complete=false
cleanup() {
    rm -rf -- "$work"
    if ! $complete && $created_user; then
        rm -f -- "$sudoers" "$home/.ssh/authorized_keys" "$lib/revoke-ssh" "$lib/install-relay.sh"
        rmdir -- "$home/.ssh" "$home" 2>/dev/null || true
        userdel "$account"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf '%s\n' "$2" >"$work/key.pub"
ssh-keygen -l -f "$work/key.pub" >/dev/null
printf 'restrict,command="%s/revoke-ssh" %s\n' "$lib" "$2" >"$work/authorized_keys"
printf '%s ALL=(root) NOPASSWD: %s/install-relay.sh --revoke *\n' "$account" "$lib" >"$work/sudoers"
/usr/sbin/visudo -c -f "$work/sudoers" >/dev/null
cat >"$work/revoke-ssh" <<'EOF'
#!/bin/bash
set -euo pipefail
export LC_ALL=C
[[ ${SSH_ORIGINAL_COMMAND:-} =~ ^FARCASTER-REVOKE-v1\ ([0-9a-f]{64})$ ]] || exit 1
exec /usr/bin/sudo -n -- /usr/local/lib/farcaster-relay/install-relay.sh --revoke "${BASH_REMATCH[1]}"
EOF

useradd -M -r -d "$home" -s /bin/sh "$account"
created_user=true
# Keep the account's key and login files writable only by root.
install -d -o root -g root -m 0755 "$home" "$home/.ssh"
install -o root -g root -m 0644 "$work/authorized_keys" "$home/.ssh/authorized_keys"
install -o root -g root -m 0755 "$1" "$lib/install-relay.sh"
install -o root -g root -m 0755 "$work/revoke-ssh" "$lib/revoke-ssh"
install -o root -g root -m 0440 "$work/sudoers" "$sudoers"
/usr/sbin/visudo -c >/dev/null
complete=true
printf 'Relay management SSH user: %s\n' "$account"
