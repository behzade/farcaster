{
  description = "Farcaster native coding-agent client";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  inputs.zig-overlay = {
    url = "github:mitchellh/zig-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      zig-overlay,
      ...
    }:
    let
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      forLinuxSystems = nixpkgs.lib.genAttrs [
        "aarch64-linux"
        "x86_64-linux"
      ];
      pkgsFor =
        system:
        import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
      rustToolchainFor = pkgs: pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      zigFor =
        system:
        zig-overlay.packages.${system}."0.17.0".overrideAttrs (
          previous:
          nixpkgs.lib.optionalAttrs (nixpkgs.lib.hasSuffix "-linux" system) {
            installPhase = previous.installPhase + ''
              patch -d "$out" -p1 < ${./packaging/zig-native-target.patch}
            '';
          }
        );
    in
    {
      nixosModules.relay = import ./packaging/relay/module.nix self;

      packages = forLinuxSystems (
        system:
        let
          pkgs = pkgsFor system;
          rustToolchain = rustToolchainFor pkgs;
          farcaster = pkgs.callPackage ./packaging/nix.nix {
            zig = zigFor system;
            rustPlatform = pkgs.makeRustPlatform {
              cargo = rustToolchain;
              rustc = rustToolchain;
            };
          };
        in
        {
          inherit farcaster;
          relay-signing-tool = pkgs.cosign;
          farcaster-relay = import ./packaging/relay {
            inherit pkgs;
            rustPlatform = pkgs.makeRustPlatform {
              cargo = rustToolchain;
              rustc = rustToolchain;
            };
          };
          default = farcaster;
        }
      );

      apps = forLinuxSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.farcaster}/bin/farcaster";
        };
      });

      checks = forLinuxSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          relay-module =
            let
              host = nixpkgs.lib.nixosSystem {
                inherit system;
                modules = [
                  self.nixosModules.relay
                  { services.farcaster-relay.enable = true; }
                ];
              };
              generator = host.config.systemd.generators.farcaster-relay;
            in
            pkgs.runCommand "check-relay-module" { } ''
              mkdir units
              ${generator} "$PWD/units"
              test -f units/farcaster-relay.service
              test -f units/farcaster-relay-update.timer
              grep -q '^Requires=farcaster-relay-prepare.service$' units/farcaster-relay.service.d/prepare.conf
              touch "$out"
            '';
          startup = pkgs.callPackage ./packaging/native-startup-test.nix {
            farcaster = self.packages.${system}.farcaster;
          };
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          nativeRuntimeLibraries =
            with pkgs;
            lib.optionals stdenv.isLinux [
              alsa-lib
              at-spi2-atk
              cairo
              cups
              dbus
              expat
              file
              fontconfig
              freetype
              glib
              gtk3
              libdrm
              libgbm
              libGL
              llvmPackages_22.libcxx
              libxml2
              libx11
              libxcb
              libxcomposite
              libxdamage
              libxext
              libxfixes
              libxkbcommon
              libxkbfile
              libxrandr
              libxshmfence
              nspr
              nss
              pango
              pciutils
              stdenv.cc.cc
              systemd
              vulkan-loader
              wayland
              zlib # Required by the downloaded linuxdeploy AppImage runtime.
            ];
        in
        {
          default = pkgs.mkShell {
            buildInputs = nativeRuntimeLibraries;
            packages = with pkgs; [
              (rustToolchainFor pkgs)
              git
              neovim
              pkg-config
              rustPlatform.bindgenHook
              (zigFor system)
            ];
            shellHook = pkgs.lib.optionalString pkgs.stdenv.isLinux ''
              export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath nativeRuntimeLibraries}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              export NIX_LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath nativeRuntimeLibraries}''${NIX_LD_LIBRARY_PATH:+:$NIX_LD_LIBRARY_PATH}"
              export NIX_LDFLAGS="-rpath ${pkgs.lib.makeLibraryPath nativeRuntimeLibraries} ''${NIX_LDFLAGS:-}"
            '';
          };
        }
      );

      formatter = forAllSystems (system: (pkgsFor system).nixfmt-tree);
    };
}
