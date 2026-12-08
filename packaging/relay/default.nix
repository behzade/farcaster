{ pkgs, rustPlatform }:
let
  inherit (pkgs) lib;
  version = "1.5.0";
  arch = pkgs.stdenv.hostPlatform.parsed.cpu.name;
  archives = {
    x86_64 = "935892e4ad570d694f7ad2780f800077b99fd72d9a56ac982792fdd04ef631b4";
    aarch64 = "99a14d2ff541711f1b175a15e0c1571a45f46c171d655cda29849d91d90a5c9c";
  };
  archive = pkgs.fetchurl {
    url = "https://github.com/n0-computer/iroh/releases/download/v${version}/iroh-relay-v${version}-${arch}-unknown-linux-musl.tar.gz";
    sha256 = archives.${arch};
  };
  probe = rustPlatform.buildRustPackage {
    pname = "farcaster-relay-probe";
    version = "1";
    src = ./probe;
    cargoLock.lockFile = ./probe/Cargo.lock;
  };
  python = pkgs.python3.withPackages (ps: [ ps.tomli-w ]);
in
pkgs.runCommand "farcaster-relay-${version}-deployment-1"
  {
    nativeBuildInputs = [ pkgs.makeWrapper ];
    meta.platforms = map (cpu: "${cpu}-linux") (builtins.attrNames archives);
  }
  ''
    mkdir -p "$out"/{bin,share} unpack
    tar xf ${archive} -C unpack
    install -m755 "$(find unpack -type f -name iroh-relay)" "$out/bin/iroh-relay"
    install -m755 ${./operator.sh} "$out/bin/operator"
    install -m755 ${./enable-operator.sh} "$out/bin/enable-operator"
    patchShebangs "$out/bin"
    ln -s ${probe}/bin/farcaster-relay-probe "$out/bin/probe"
    cp ${./manage.py} "$out/share/manage.py"
    cp ${./farcaster-relay.service} "$out/share/farcaster-relay.service"
    cp ${./daily.service} "$out/share/farcaster-relay-update.service"
    cp ${./daily.timer} "$out/share/farcaster-relay-update.timer"
    mkdir -p "$out/lib/systemd/system"
    for unit in "$out"/share/*.service "$out"/share/*.timer; do
      ln -s "$unit" "$out/lib/systemd/system/"
    done
    makeWrapper ${python}/bin/python3 "$out/bin/farcaster-relay" \
      --add-flags "$out/share/manage.py" --set FARCASTER_RELAY_PACKAGE "$out" \
      --prefix PATH : ${
        lib.makeBinPath [
          pkgs.cosign
          pkgs.nix
          pkgs.systemd
          pkgs.coreutils
        ]
      }
  ''
