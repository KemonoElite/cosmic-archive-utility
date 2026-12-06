name := 'cosmic-archive-utility'
export APPID := 'io.github.KemonoElite.ArchiveUtility'

rootdir := ''
prefix := '/usr'

base-dir := absolute_path(clean(rootdir / prefix))

export INSTALL_DIR := base-dir / 'share'

cargo-target-dir := env('CARGO_TARGET_DIR', 'target')
bin-src := cargo-target-dir / 'release' / name
bin-dst := base-dir / 'bin' / name

desktop := APPID + '.desktop'
desktop-src := 'target/xdgen' / desktop
desktop-dst := clean(rootdir / prefix) / 'share' / 'applications' / desktop

metainfo := APPID + '.metainfo.xml'
metainfo-src := 'target/xdgen' / metainfo
metainfo-dst := clean(rootdir / prefix) / 'share' / 'metainfo' / metainfo

icon-src := 'res' / 'icons' / 'hicolor' / 'scalable' / 'apps' / APPID + '.svg'
icon-dst := clean(rootdir / prefix) / 'share' / 'icons' / 'hicolor' / 'scalable' / 'apps' / APPID + '.svg'

# Default recipe which runs `just build-release`
default: build-release

# Runs `cargo clean`
clean:
    cargo clean

# Removes vendored dependencies
clean-vendor:
    rm -rf .cargo vendor vendor.tar

# `cargo clean` and removes vendored dependencies
clean-dist: clean clean-vendor

# Compiles with debug profile
build-debug *args:
    cargo build {{args}}

# Compiles with release profile
build-release *args: (build-debug '--release' args)

# Compiles release profile with vendored dependencies
build-vendored *args: vendor-extract (build-release '--frozen --offline' args)

# Runs a clippy check
check *args:
    cargo clippy --all-features {{args}} -- -W clippy::pedantic

# Runs a clippy check with JSON message format
check-json: (check '--message-format=json')

# Developer target
dev *args:
    cargo fmt
    just run {{args}}

# Run with debug logs
run *args:
    cargo build --release
    env RUST_LOG=cosmic_archive_utility=debug RUST_BACKTRACE=full {{bin-src}} {{args}}

# Run tests (the backend tests need 7zz or 7z in $PATH)
test *args:
    cargo test {{args}}

# Installs files
install:
    install -Dm0755 {{bin-src}} {{bin-dst}}
    install -Dm0644 {{desktop-src}} {{desktop-dst}}
    install -Dm0644 {{metainfo-src}} {{metainfo-dst}}
    install -Dm0644 {{icon-src}} {{icon-dst}}

# Uninstalls installed files
uninstall:
    rm -f {{bin-dst}} {{desktop-dst}} {{metainfo-dst}} {{icon-dst}}

flatpak-manifest := 'flatpak' / APPID + '.json'
flatpak-generator := 'https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/9d86d336a39b9af38b86f114b6ce5820fe260f91/cargo/flatpak-cargo-generator.py'

# Lists the crates in Cargo.lock for flatpak-builder (needs python3 with aiohttp and tomlkit)
flatpak-sources:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p target
    if [ ! -f target/flatpak-cargo-generator.py ]; then
        curl -fsSL -o target/flatpak-cargo-generator.py '{{flatpak-generator}}'
    fi
    python3 target/flatpak-cargo-generator.py Cargo.lock -o flatpak/cargo-sources.json

# Builds the Flatpak and installs it for this user
flatpak: flatpak-sources
    flatpak-builder --user --install --force-clean --install-deps-from=flathub --state-dir=.flatpak-builder build-dir {{flatpak-manifest}}

# Builds ArchiveUtility.flatpak, a single file that `flatpak install` takes
flatpak-bundle: flatpak-sources
    flatpak-builder --force-clean --install-deps-from=flathub --state-dir=.flatpak-builder --repo=repo build-dir {{flatpak-manifest}}
    flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo repo ArchiveUtility.flatpak {{APPID}}

# Runs the installed Flatpak with debug logs
flatpak-run *args:
    flatpak run --env=RUST_LOG=cosmic_archive_utility=debug {{APPID}} {{args}}

# Vendor dependencies locally
vendor:
    #!/usr/bin/env bash
    mkdir -p .cargo
    cargo vendor --locked --sync Cargo.toml | head -n -1 > .cargo/config.toml
    echo 'directory = "vendor"' >> .cargo/config.toml
    echo >> .cargo/config.toml
    echo '[env]' >> .cargo/config.toml
    if [ -n "${SOURCE_DATE_EPOCH}" ]
    then
        source_date="$(date -d "@${SOURCE_DATE_EPOCH}" "+%Y-%m-%d")"
        echo "VERGEN_GIT_COMMIT_DATE = \"${source_date}\"" >> .cargo/config.toml
    fi
    if [ -n "${SOURCE_GIT_HASH}" ]
    then
        echo "VERGEN_GIT_SHA = \"${SOURCE_GIT_HASH}\"" >> .cargo/config.toml
    fi
    tar pcf vendor.tar .cargo vendor
    rm -rf .cargo vendor

# Extracts vendored dependencies
vendor-extract:
    rm -rf vendor
    tar pxf vendor.tar
