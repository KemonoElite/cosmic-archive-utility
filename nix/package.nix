{
  lib,
  stdenv,
  rustPlatform,
  just,
  libcosmicAppHook,
  _7zz,
  coreutils,
}:

rustPlatform.buildRustPackage {
  pname = "cosmic-archive-utility";
  version = (lib.importTOML ../Cargo.toml).package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../build.rs
      ../i18n
      ../i18n.toml
      ../justfile
      ../res
      ../src
      ../tests
    ];
  };

  cargoLock = {
    lockFile = ../Cargo.lock;
    # libcosmic and friends are git dependencies
    allowBuiltinFetchGit = true;
  };

  nativeBuildInputs = [
    just
    libcosmicAppHook
  ];

  # Bake the 7-Zip binary in, so the app works without 7zz in $PATH.
  # It can still be overridden at runtime with $ARCHIVE_UTILITY_7ZZ or in Settings.
  env.ARCHIVE_UTILITY_7ZZ = "${_7zz}/bin/7zz";
  # 7-Zip holds its output back when it goes to a pipe; stdbuf makes the benchmark
  # report each test as it finishes
  env.ARCHIVE_UTILITY_STDBUF = "${coreutils}/bin/stdbuf";

  # The backend tests run real 7-Zip commands
  nativeCheckInputs = [ _7zz ];

  dontUseJustBuild = true;
  dontUseJustCheck = true;

  justFlags = [
    "--set"
    "prefix"
    (placeholder "out")
    "--set"
    "cargo-target-dir"
    "target/${stdenv.hostPlatform.rust.cargoShortTarget}"
  ];

  meta = {
    description = "Archive manager for the COSMIC desktop, powered by 7-Zip";
    homepage = "https://github.com/KemonoElite/cosmic-archive-utility";
    license = lib.licenses.gpl3Only;
    mainProgram = "cosmic-archive-utility";
    platforms = lib.platforms.linux;
  };
}
