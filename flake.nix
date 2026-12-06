{
  description = "Archive Utility: an archive manager for the COSMIC desktop, powered by 7-Zip";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      appId = "io.github.KemonoElite.ArchiveUtility";

      # The archive types Archive Utility opens, read from its desktop entry
      mimeTypes =
        let
          lines = lib.splitString "\n" (builtins.readFile ./res/${appId}.desktop);
          line = lib.findFirst (l: lib.hasPrefix "MimeType=" l) "MimeType=" lines;
        in
        lib.filter (m: m != "") (lib.splitString ";" (lib.removePrefix "MimeType=" line));
    in
    {
      packages = forAllSystems (pkgs: rec {
        cosmic-archive-utility = pkgs.callPackage ./nix/package.nix { };
        default = cosmic-archive-utility;
      });

      overlays.default = final: _prev: {
        cosmic-archive-utility = final.callPackage ./nix/package.nix { };
      };

      nixosModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.cosmic-archive-utility;
          package =
            if cfg.rarSupport then cfg.package.override { _7zz = pkgs._7zz-rar; } else cfg.package;
        in
        {
          options.programs.cosmic-archive-utility = {
            enable = lib.mkEnableOption "Archive Utility, the 7-Zip powered archive manager for COSMIC";

            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              defaultText = lib.literalExpression "cosmic-archive-utility.packages.\${system}.default";
              description = "The Archive Utility package to use.";
            };

            rarSupport = lib.mkOption {
              type = lib.types.bool;
              default = false;
              description = ''
                Use the 7-Zip build that can extract RAR archives. Its RAR code is
                unfree, so this needs `nixpkgs.config.allowUnfree = true`.
              '';
            };

            setAsDefault = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Make Archive Utility the default application for archive files.";
            };
          };

          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ package ];
            xdg.mime.defaultApplications = lib.mkIf cfg.setAsDefault (
              lib.genAttrs mimeTypes (_: "${appId}.desktop")
            );
          };
        };

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
            _7zz
            cargo
            clippy
            just
            # `just flatpak`: flatpak-builder and the Cargo source generator's modules
            flatpak-builder
            (python3.withPackages (p: [
              p.aiohttp
              p.tomlkit
            ]))
            rust-analyzer
            rustc
            rustfmt
          ];
          # winit and wgpu load these at runtime
          LD_LIBRARY_PATH = lib.makeLibraryPath (
            with pkgs;
            [
              libGL
              libxkbcommon
              vulkan-loader
              wayland
            ]
          );
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-rfc-style);
    };
}
