{
  lib,
  rustPlatform,
  pkg-config,
  sqlite,
  alsa-lib,
  fontconfig,
  # true builds the window app (`chatcli-gui`) too. Off by default: the terminal app (`chatcli`)
  # alone skips Slint, winit and the audio crates, about 500 crates instead of 800.
  withGui ? false,
}:

let
  # Each binary's package; cargo builds them and everything they use, nothing more.
  packages = [ "chatcli" ] ++ lib.optionals withGui [ "chatcli-gui" ];
  packageFlags = lib.concatMap (p: [ "-p" p ]) packages;
in
rustPlatform.buildRustPackage {
  pname = if withGui then "chatcli-with-gui" else "chatcli";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;
  # Only what cargo reads, so editing docs, the relay or these Nix files does not rebuild it.
  # The window app embeds its icons from assets/.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../assets
    ];
  };
  cargoLock = {
    lockFile = ../Cargo.lock;
    # Ratatui comes from git until its next release (see [patch.crates-io] in Cargo.toml). One
    # hash covers every crate from that repo and rev; update it when the rev changes.
    outputHashes."ratatui-0.30.2" = "sha256-sgfS2o17cT+Vr7wXSI0sZaPld2D96CyOcGVThDNyPHA=";
  };

  cargoBuildFlags = packageFlags;

  # nixpkgs' cargo setup hook sets LIBSQLITE3_SYS_USE_PKG_CONFIG=1, which links the system
  # sqlite instead of rusqlite's bundled copy. libdbus is vendored by keyring (and the
  # notification code shares it) and needs nothing. The window app's text goes through
  # fontconfig and its audio output (cpal) links ALSA.
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [
    sqlite
  ]
  ++ lib.optionals withGui [
    alsa-lib
    fontconfig
  ];

  # Tests run in CI and in the dev shell (`cargo test`), not on every install. `nix flake check`
  # turns them back on (see `checks` in flake.nix).
  doCheck = false;

  meta = {
    description = "A quick and easy-to-use TUI for WhatsApp and MS Teams";
    homepage = "https://github.com/Page011/chatCLI";
    license = lib.licenses.asl20;
    mainProgram = "chatcli";
    platforms = lib.platforms.linux;
  };
}
