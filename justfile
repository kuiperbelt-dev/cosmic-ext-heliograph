name := 'cosmic-ext-heliograph'
export APPID := 'dev.kuiperbelt.Heliograph'

rootdir := ''
prefix := '/usr'

base-dir := absolute_path(clean(rootdir / prefix))

cargo-target-dir := env('CARGO_TARGET_DIR', 'target')
bin-src := cargo-target-dir / 'release' / name
bin-dst := base-dir / 'bin' / name

applet-name := name + '-applet'
applet-src := cargo-target-dir / 'release' / applet-name
applet-dst := base-dir / 'bin' / applet-name
applet-desktop-src := 'res' / (APPID + '.Applet.desktop')
applet-desktop-dst := base-dir / 'share' / 'applications' / (APPID + '.Applet.desktop')

desktop-src := 'res' / (APPID + '.desktop')
desktop-dst := base-dir / 'share' / 'applications' / (APPID + '.desktop')

metainfo-src := 'res' / (APPID + '.metainfo.xml')
metainfo-dst := base-dir / 'share' / 'metainfo' / (APPID + '.metainfo.xml')

man-src := 'res' / (name + '.1')
man-dst := base-dir / 'share' / 'man' / 'man1' / (name + '.1')
applet-man-src := 'res' / (applet-name + '.1')
applet-man-dst := base-dir / 'share' / 'man' / 'man1' / (applet-name + '.1')

service-src := 'res' / (APPID + '.Daemon.service')
service-dst := base-dir / 'share' / 'dbus-1' / 'services' / (APPID + '.Daemon.service')

autostart-src := 'res' / (APPID + '.autostart.desktop')
autostart-dst := clean(rootdir / '/etc') / 'xdg' / 'autostart' / (APPID + '.desktop')

icon-src := 'res' / (APPID + '.svg')
icon-dst := base-dir / 'share' / 'icons' / 'hicolor' / 'scalable' / 'apps' / (APPID + '.svg')
icon-symbolic-src := 'res' / (APPID + '-symbolic.svg')
icon-symbolic-dst := base-dir / 'share' / 'icons' / 'hicolor' / 'symbolic' / 'apps' / (APPID + '-symbolic.svg')

default: build-release

clean:
    cargo clean

build-debug *args:
    cargo build {{args}}

build-release *args: (build-debug '--release' args)

test *args:
    env -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS cargo test --release --workspace {{args}}

build-vendored *args: vendor (build-release '--frozen --offline' args)

vendor:
    #!/usr/bin/env bash
    set -euxo pipefail
    rm -rf .cargo .cargo-vendor
    mkdir -p .cargo
    cargo vendor --locked .cargo-vendor > .cargo/config.toml

# Rewrites THIRD-PARTY-LICENSES.md and fails if a crate's license does not fit AGPL-3.0-or-later.
third-party:
    scripts/gen-third-party.py > THIRD-PARTY-LICENSES.md

fmt:
    cargo fmt --check

install:
    install -Dm0755 {{bin-src}} {{bin-dst}}
    install -Dm0644 {{desktop-src}} {{desktop-dst}}
    install -Dm0755 {{applet-src}} {{applet-dst}}
    install -Dm0644 {{applet-desktop-src}} {{applet-desktop-dst}}
    install -Dm0644 {{metainfo-src}} {{metainfo-dst}}
    install -Dm0644 {{man-src}} {{man-dst}}
    install -Dm0644 {{applet-man-src}} {{applet-man-dst}}
    install -Dm0644 {{service-src}} {{service-dst}}
    install -Dm0644 {{autostart-src}} {{autostart-dst}}
    install -Dm0644 {{icon-src}} {{icon-dst}}
    install -Dm0644 {{icon-symbolic-src}} {{icon-symbolic-dst}}

uninstall:
    rm -f {{bin-dst}} {{applet-dst}} {{applet-desktop-dst}} {{desktop-dst}} {{metainfo-dst}} {{man-dst}} {{applet-man-dst}} {{service-dst}} {{autostart-dst}} {{icon-dst}} {{icon-symbolic-dst}}
