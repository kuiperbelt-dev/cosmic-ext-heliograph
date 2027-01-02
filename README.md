<img src="https://raw.githubusercontent.com/kuiperbelt-dev/cosmic-ext-heliograph/main/res/dev.kuiperbelt.Heliograph.svg" alt="" width="96" align="right">

# Heliograph

Connects your Android phone to your COSMIC desktop. Photos, files and copied text go back and forth over your own Wi-Fi, without a cable or an account.

[Manual](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/docs/MANUAL.md) · [kuiperbelt.dev/heliograph](https://kuiperbelt.dev/heliograph/) · [What's new](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/CHANGELOG.md)

![Heliograph with a phone's notifications, stacked by app, and its latest pictures](https://raw.githubusercontent.com/kuiperbelt-dev/cosmic-ext-heliograph/main/docs/images/overview.png)

The phone's notifications show up on the computer, and you can answer messages from there. New photos are copied to your Pictures folder. You can look through the phone's files without copying them first, drag them into your file manager, and make the phone ring when you can't find it. The phone runs the free [KDE Connect](https://kdeconnect.kde.org) app, so there's nothing of mine to install on it.

## Install

For Pop!_OS, Ubuntu 24.04 or newer, Debian 13, and Fedora 44 and 45, on 64-bit Intel and AMD processors. Heliograph is made for COSMIC; the panel icon doesn't work without it.

On Pop!_OS, Ubuntu and Debian, add my package source once, and you get updates with the rest of your system:

```sh
wget https://apt.kuiperbelt.dev/kuiperbelt-archive.deb
sudo apt install ./kuiperbelt-archive.deb
sudo apt update
sudo apt install cosmic-ext-heliograph
```

After that all my apps are in COSMIC Store too.

On Fedora:

```sh
sudo curl -Lo /etc/yum.repos.d/kuiperbelt.repo \
  https://dnf.kuiperbelt.dev/kuiperbelt.repo
sudo dnf install cosmic-ext-heliograph
```

To install without the package source, download the `.deb` from the [releases page](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/releases), open a terminal in that folder and run `sudo apt install ./cosmic-ext-heliograph_*_amd64.deb`. The Fedora `.rpm` is on the same page.

If you also install [Previewer](https://github.com/kuiperbelt-dev/cosmic-ext-previewer), pictures and files from the phone open in it.

## First steps

1. Install **KDE Connect** on the phone, from Google Play or F-Droid, and open it. The phone and the computer have to be on the same network.
2. In Heliograph, choose **+ Add**, pick your phone and click **Pair**. Accept on the phone if both show the same code.
3. In KDE Connect on the phone, open this computer and allow what you want to use. Photos and files need **Filesystem access**.
4. Turn on **Copy new pictures** and **Share copied text** on the Overview.

Before you need **Find my phone**, allow KDE Connect to show full screen notifications in Android's own Settings. Without that, a phone with its screen off doesn't ring. The [manual](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/docs/MANUAL.md#find-my-phone) says where that is.

| Key | Does |
|---|---|
| Ctrl+N | Add a phone |
| Space | Look at a file on the phone |
| Ctrl+S | Copy it to the computer |
| Ctrl+? | All keys |

## Known limits

- It has been tried with one real phone, a Samsung with Android.
- iPhones can be paired, but that's untested, and they don't let other apps at their photos and files.
- It doesn't show the phone's text messages or calls yet.
- To copy from the phone, press **Send Clipboard** in KDE Connect's notification after copying. Android doesn't let it happen by itself.
- Deleting on the phone can't be undone.
- Quit KDE Connect or GSConnect on the computer first. They use the same connection.
- English only.

## Privacy and files

Heliograph doesn't collect anything. It connects only to phones on your own network, and the connection is encrypted.

| Where | What |
|---|---|
| `~/Pictures/<phone's name>/` | Photos and videos copied from the phone |
| `~/Downloads/` | Files you share from the phone |
| `~/.config/cosmic-ext-heliograph/` | This computer's key, your phones and their settings, the last 50 things sent, and which photos were copied |
| `~/.local/state/cosmic-ext-heliograph/` | Window size, last page and folder |
| `~/.cache/cosmic-ext-heliograph/` | Files you looked at, removed later |

Copied text isn't stored. You can choose other folders for photos and files in Settings.

## Build it yourself

You need a current stable [Rust](https://rustup.rs) and these packages:

```sh
sudo apt install build-essential just pkg-config libxkbcommon-dev fuse3
git clone https://github.com/kuiperbelt-dev/cosmic-ext-heliograph
cd cosmic-ext-heliograph
just build-release
sudo just install
```

## Feedback and contributing

My apps don't phone home, so I only know what you tell me. What broke, what's missing, what gets on your nerves? [Send feedback](https://kuiperbelt.dev/feedback/) or open an [issue](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/issues). Tell me if you like something, too, and which phone you use.

If you like to tinker, it's all here. Take Heliograph apart, build your own version, send me a pull request. [docs/DESIGN.md](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/docs/DESIGN.md) explains how it works inside.

## License

[AGPL-3.0-or-later](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/LICENSE). [THIRD-PARTY-LICENSES.md](https://github.com/kuiperbelt-dev/cosmic-ext-heliograph/blob/main/THIRD-PARTY-LICENSES.md) lists everything built into it.

COSMIC is a trademark of System76, Inc. KDE Connect is made by the KDE community. Heliograph is an independent project and is not affiliated with or endorsed by either.

This project was written with substantial help from AI coding tools, and reviewed and tested by a human.
