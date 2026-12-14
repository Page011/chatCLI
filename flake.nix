{
  description = "A quick and easy-to-use TUI for Whatsapp and MS Teams";

  inputs.nixpkgs.url = "github:Nixos/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: {
        # The terminal app (`chatcli`) alone, without the window app's crates and libraries.
        default = pkgs.callPackage ./nix/package.nix { };
        # Both apps: `chatcli` (terminal) and `chatcli-gui` (window).
        gui = pkgs.callPackage ./nix/package.nix { withGui = true; };
      });

      # `nix flake check`: both apps built with every crate's tests. The build sandbox has no fonts,
      # and without one the window app's layout tests (crates/gui/tests/layout.rs) measure text
      # wrongly and fail, so they get DejaVu through fontconfig.
      checks = forAllSystems (pkgs: {
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.gui.overrideAttrs {
          doCheck = true;
          cargoTestFlags = [ "--workspace" ];
          FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          # The window app's libraries too, so `cargo build --workspace` works in the shell.
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.gui ];

          packages = with pkgs; [
            clippy
            rustfmt
            bun
          ];
        };
      });
    };
}
