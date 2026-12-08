#!/bin/sh
set -eu
set -f
# This forced command accepts only known operator verbs. sshd supplies SSH_ORIGINAL_COMMAND.
case ${SSH_ORIGINAL_COMMAND:-} in
  'FARCASTER-RELAY-v1 '*)
    set -- $SSH_ORIGINAL_COMMAND
    [ "$#" = 3 ] || exit 2
    case "$2" in status|check|upgrade|auto-on|auto-off) ;; *) exit 2 ;; esac
    case "$3" in ''|*[!a-z0-9.-]*) exit 2 ;; esac
    exec sudo -n -- /nix/var/nix/profiles/farcaster-relay/bin/farcaster-relay remote "$2" "$3" ;;
  'FARCASTER-REVOKE-v1 '*)
    set -- $SSH_ORIGINAL_COMMAND
    [ "$#" = 2 ] && [ "${#2}" = 64 ] || exit 2
    case "$2" in *[!0-9a-f]*) exit 2 ;; esac
    exec sudo -n -- /nix/var/nix/profiles/farcaster-relay/bin/farcaster-relay revoke "$2" ;;
  *) exit 2 ;;
esac
