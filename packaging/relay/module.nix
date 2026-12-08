self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.farcaster-relay;
  package = self.packages.${pkgs.stdenv.hostPlatform.system}.farcaster-relay;
in
{
  options.services.farcaster-relay.operatorKey = lib.mkOption {
    type = lib.types.nullOr lib.types.singleLineStr;
    default = null;
    description = "SSH public key explicitly authorized to administer this relay.";
  };
  options.services.farcaster-relay.enable = lib.mkEnableOption "the Farcaster-managed relay using /etc/farcaster-relay/relay.toml";

  config = lib.mkIf cfg.enable {
    users.groups.farcaster-relay-operator = lib.mkIf (cfg.operatorKey != null) { };
    users.users.farcaster-relay-operator = lib.mkIf (cfg.operatorKey != null) {
      isSystemUser = true;
      group = "farcaster-relay-operator";
      shell = pkgs.bash;
      openssh.authorizedKeys.keys = [
        ''restrict,command="/nix/var/nix/profiles/farcaster-relay/bin/operator" ${cfg.operatorKey}''
      ];
    };
    security.sudo.extraRules = lib.optional (cfg.operatorKey != null) {
      users = [ "farcaster-relay-operator" ];
      commands =
        map
          (args: {
            command = "/nix/var/nix/profiles/farcaster-relay/bin/farcaster-relay ${args}";
            options = [ "NOPASSWD" ];
          })
          [
            "remote *"
            "revoke *"
          ];
    };
    # Resolve the units from the selected generation on every systemd reload.
    systemd.generators.farcaster-relay = pkgs.writeShellScript "farcaster-relay-generator" ''
      set -eu
      share=/nix/var/nix/profiles/farcaster-relay/share
      if [ ! -d "$share" ]; then share=${package}/share; fi
      for unit in farcaster-relay.service farcaster-relay-update.service farcaster-relay-update.timer; do
        ${pkgs.coreutils}/bin/ln -s "$share/$unit" "$1/$unit"
      done
      ${pkgs.coreutils}/bin/mkdir -p "$1/farcaster-relay.service.d"
      printf '%s\n' '[Unit]' 'Requires=farcaster-relay-prepare.service' 'After=farcaster-relay-prepare.service' > "$1/farcaster-relay.service.d/prepare.conf"
    '';
    systemd.targets.multi-user.wants = [ "farcaster-relay.service" ];
    systemd.targets.timers.wants = [ "farcaster-relay-update.timer" ];
    environment.systemPackages = [ package ];
    systemd.services.farcaster-relay-prepare = {
      description = "Prepare the Farcaster relay profile and health-check keys";
      after = [ "nix-daemon.socket" ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${package}/bin/farcaster-relay ensure";
      };
    };
  };
}
