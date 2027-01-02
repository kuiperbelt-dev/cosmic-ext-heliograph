# Heliograph design

Heliograph connects an Android phone to the COSMIC™ desktop over the local network, using the KDE Connect protocol, so
the phone side is the existing KDE Connect app. This document says how the code is built.

## Parts

- `crates/core` (`heliograph-core`): everything but the window. The protocol, TLS, pairing, discovery, the plugins
  and the D-Bus API. No widgets, no libcosmic.
- `src/` (`cosmic-ext-heliograph`): the main program has two modes. `daemon` runs the core and the D-Bus service;
  `gui` (the default) is the window, which only talks to the daemon over D-Bus and starts it when it is not running.
  `cosmic-ext-heliograph-applet` is the panel icon, a second client of the same kind.
- One daemon runs: it locks `daemon.lock` in the state folder before it writes or sends anything, and a second one
  stops there.
- The daemon is the only part that touches the network. The panel icon uses that API, and Sextant will; neither
  touches protocol code.

## The protocol library

The `kdeconnect-proto` crate (0.2.1, MIT) was read and not used: its TLS verifier returns "valid" for every
handshake signature, so a peer that has seen a paired certificate could pass as the paired phone; it has no payload
(file) transfer; it drops a packet that arrives in pieces; it hardcodes its ports and bind addresses. Heliograph
has its own transport on `rustls` with the `ring` provider (about 1,000 lines in `crates/core`).

## Wire format (protocol version 8)

- Packets are one JSON object per line: `id` (milliseconds), `type`, `body`, and for payloads `payloadSize` and
  `payloadTransferInfo {port}`. A line over 8 MiB closes the link. Packets may arrive in any number of pieces.
- Discovery: the identity packet goes out as UDP, by broadcast to 255.255.255.255:1716 at start and every 60 s while
  this computer is on a network whose router a paired device was connected on; `Announce` sends it anywhere, and
  `ConnectAddress` to an address the user types. The listener is UDP 1716 (address reuse on; if another program holds the port the
  daemon runs without discovery and still accepts connections).
- A device that hears an identity connects to its `tcpPort`, sends its own identity in the clear, then is the TLS
  *server*; the device that accepted the connection is the TLS client. We listen on the first free of 1716-1764,
  as the app ignores an announcement of any other port. Both sides send their identity again inside TLS and the two must agree. Protocol versions below 8 are ignored.
- Sources outside the local network (anything but loopback, private and link-local ranges) are ignored for
  discovery and connections.
- Files: the sender listens on a free port of 1739-1764 and puts it in `payloadTransferInfo`; the receiver
  connects and does TLS as the client; the sender is the TLS server. Both ends must present the pinned certificate
  of the other.

## Connecting from this side

The phone does not need to reach the computer (no open ports). For each paired device without a link the daemon
tries, every 20 s:

1. the last address it was connected at (kept in its trust file), and, when that one refuses, port 1716; the
   app's other ports 1716-1764 at most every 180 s;
2. what mDNS reports for `_kdeconnect._udp` (`avahi-browse`);
3. at most every 180 s, port 1716 of every host of a known subnet (at most a /24 each).

**Known networks.** A stranger's network is never probed. The trust file keeps, per device, the hardware addresses
of the routers of the networks it was connected on (the last 32), which tells two networks with the same address
range apart. Steps 1 and 3 happen only for a subnet whose router is in that list (an address beyond the subnets
counts when any router present is). A subnet whose router cannot be told (no default route, no neighbor entry)
is unknown. On an unknown network only an mDNS service that announces the paired device's own id is dialed, and
the phone can connect to us; either makes the network known.

Only the paired certificate is accepted. Connections to one address are 1.5 s apart, because the Android app
drops one that follows another within a second. A device has one link: a new one replaces the old, whoever opened
it. After the computer sleeps, the old links are dropped. `--bind-only` and the tests do none of this
(`NetConfig::loopback`; tests that need it connect to 127.0.0.1 without mDNS or sweep, with a made-up router).

## Sending

`send.rs`. Android; other peers only where noted.

- **Links and text** go over the link as `kdeconnect.share.request` with `url` or `text`. A link is one `http://`
  or `https://` address with no spaces; everything else is text, which the phone puts on its clipboard. The phone
  shows a link as a notification to tap. At most 256 KiB.
- **Files** are written over SFTP, so this computer opens no port: into a folder of the phone's storage when one
  is given (see "The phone's files"), otherwise into `Download` of the phone's first storage that has one. Pictures and videos go into `DCIM/Camera` and keep their time, so they are in the
  gallery's camera album in the right place. Each is entered in the picture record (its new name, and the SHA-256 of its
  content) before it gets that name, so it is not copied back. One that is there already is not sent again: the
  camera folder's files of the same size are read and compared, up to the first difference, the one with the same
  name and time first. Equal content counts, whatever the name or date.
  Without a `DCIM/Camera` folder they go into `Download`. The data goes into `.heliograph-<our id, 8>-<random>.part`; when all of it is there and the size
  matches, it is renamed to the file's name, or `name (1).ext`, `(2)` and so on. Names are compared without case.
  A file on the phone is never replaced (the rename refuses). A failed or canceled send removes the part; one left
  behind by a lost connection is removed by the next send.
- The protocol's own way (we listen on a payload port) is used only when the phone itself opened the connection,
  so it is known to reach us, and it offers no file server or the SFTP way failed.
- **Folders** (`send_folder.rs`) go over SFTP only, into the given folder or Download, never the camera album. The
  folder is listed here first, without following links (32 deep, 100,000 entries at most; links, pipes, devices,
  unusable names, and what cannot be read or changes while it is sent are counted and left out, told by `LeftOut`
  before `FileSent`). It gets a new folder on the phone
  (`name (1)` when taken), so nothing is merged. Each file is written as a `.part` beside that folder, then renamed
  into it. Progress is bytes of all of it, with the file under way of how many. A failed send is tried again whole.
- **Find my phone** sends `kdeconnect.findmyphone.request`.

## The phone's files

`browse.rs`. Looking through a paired Android phone's storage, copying from it, and deleting, renaming and making
folders on it. The only other writing to the phone is sending a file.

- A new name is a plain file name that is not blank and that nothing else in the folder has, without regard to
  case. The server's rename and mkdir refuse a taken name too. What delete protects cannot be renamed. A change of
  case alone goes by way of `(renaming) <old name>`, numbered when taken, which is what stays if the connection is
  lost in between.
- A path is used only when it is one of the storage roots in the phone's SFTP offer or below one, with no empty,
  `.` or `..` part. An empty path is `Download`.
- One SFTP connection is kept for listing and closed 30 s after its last use. A copy has a connection of its own.
- A copy takes chosen files and folders, with what is in them (32 folders deep, 100,000 entries at most), into a
  folder on this computer, the download folder unless another is chosen. Links on the phone are skipped. Hidden
  files inside folders are left out unless asked for.
- Names from the phone must be plain file names. A chosen folder becomes a new folder (`name (1)` when the name is
  taken), so nothing is merged or written through a link that was there. A file is written to a hidden
  `.heliograph-<random>.part`, gets the phone's time, then its name or `name (1).ext`; nothing is replaced.
- A copy does not enter the picture record: the picture folder still gets those pictures.
- Each chosen item that arrived is one entry in the list of the last 50.
- A canceled or broken copy removes the part and keeps the files that are complete.

Deleting cannot be undone (SFTP has no trash):

- The call names each entry with its size and `phone_time` as listed. All are compared with the phone before any
  is deleted; one that differs stays (`changed`).
- Only paths strictly below a storage root. `DCIM`, `DCIM/Camera`, `Download`, `Pictures`, `Documents`, `Movies`,
  `Music` and `Android` themselves stay, and so does everything below `Android` (`protected`). Case, and dots and
  spaces at the end of a name, do not get around this.
- A link is removed as a link. A path that goes through a link is refused (`outside`).
- A folder with something in it needs the `contents` flag. What is inside is not compared one by one.
- A deletion is one of `Transfers` (`delete`), counted in files and folders, which `CancelCopy` stops. What is not
  deleted by then is kept with the code `canceled`.
- The answer lists every path deleted, also inside folders, and every path kept with its code. A broken
  connection keeps the rest (`connection`).
- Deletions are not in the list of the last 50, and do not change the picture record.

## Looking at a file

`look.rs` (daemon), `src/viewer.rs` (window). A file of the phone opens without being copied to a folder of the
person's.

- The daemon fetches it into `$XDG_CACHE_HOME/cosmic-ext-heliograph/preview/<phone>/<key>/<name>` (folders 0700,
  the file 0400). The key is a hash of the path, size and time the phone gives at that moment, so an unchanged
  file is shown from there without being read again. It is not in the list of the last 50 or the picture record.
- At the daemon's start and before each fetch, copies unused for a day go, then the longest unused beyond 2 GB,
  never the one asked for. Only folders of that shape and the plain files in them are removed; no link is
  followed. Unpairing removes the phone's.
- One fetch per phone: a new one, `CancelLook`, or unpairing stops it. The window gives it up when its folder is
  no longer shown, and shows a row for it after half a second.
- The window picks the program from the name's type (`mime/globs2`): Previewer (`dev.kuiperbelt.Previewer`) when
  it is installed and its desktop file lists the type, else the desktop's usual program (`xdg-mime`, started with
  `gio launch`). Scripts and desktop files go to the program for plain text. Programs and packages, and names
  without a known type, have no preview and are not fetched.

## Dragging files out

`phonefs.rs` (daemon), `src/ui/drag.rs` (window). A file manager takes only `file://` addresses and copies the files
itself after the drop, so each needs a path before anything is fetched. The daemon shows a connected phone's storage as
a read-only folder, a FUSE file system (crate `fuser`, without libfuse) mounted through `fusermount3`.

- `PhoneFolder` mounts it at `$XDG_RUNTIME_DIR/cosmic-ext-heliograph/<phone name>`, without asking the phone; the
  start of the id is added when another phone has that name or folder. One that was unmounted by something else is
  mounted again. The
  phone's path `/storage/x` is that folder followed by `/storage/x`. A daemon given `--state-dir` or `--bind-only`
  mounts below its state folder instead, in `mounts/`.
- Only this user gets in (no `allow_other`); `ro`, `nosuid`, `nodev`, `noexec`.
- The same limits as listing and copying: the storage roots and what is below them, no links, no names that are not
  plain file names. What leads to a root is made up by the daemon.
- **Nothing hangs.** Every request is answered within 14 s, with `EIO` when the phone does not, and at once when its
  link is gone. After one has run out of time, the phone's requests fail at once for 10 s. The thread that reads the
  kernel's requests never waits for the phone. The kernel is told to give the mount up after 60 s.
- Files are opened with `FOPEN_DIRECT_IO`: every read reaches the daemon. The kernel's own cache keeps one size and
  one set of pages for a path, shared by all programs, which would hide a change from a reader.
- A file read from front to back is fetched ahead over the connection that listing uses: 256 KiB first, then up to
  3 MB at once, less after a fetch that took over 4 s. After each fetch the file's size and time are compared with
  those at opening, before any of it is given out; a changed file gives `EIO` from then on.
- Unmounted after 10 idle minutes with nothing open, on unpairing, and when the daemon stops. What a killed daemon
  left mounted is cleared at start: only folders directly in ours that `/proc/self/mountinfo` lists and that answer
  "not connected".
- The window starts a drag when a press on an entry moves more than 8 px: it calls `PhoneFolder`, then puts a
  `text/uri-list` on the pointer, offering copy only. A press on a selected entry carries the selection, on another only
  that one. A click that would open a folder or give up a selection waits for the release. A drop back on the window
  is ignored.

## Small pictures

`preview.rs`, `exif.rs`. `PhonePreview` gives the window a small picture of a picture on the phone. The daemon
only reads and cuts out bytes; the window decodes them.

- A JPEG is read from its start, a piece (63 KB) at a time and at most 256 KB, until the preview in its EXIF data
  is complete. The EXIF orientation comes with it and turns the preview the right way round.
- Without a preview, a JPEG, PNG, WebP or GIF of at most 1 MB is read whole. Anything else, and videos, have none.
- The path must be in the phone's storage and a regular file there (not a link). Nothing is written to disk.
- Three are read at once, one while files are being copied either way or the picture check runs, and none
  starts or reads on while a folder is being listed.
- The window asks only for the entries in view, three at a time, in the order they stand there, so what has just
  scrolled into view is asked next; what has left the view or the folder is not asked for. It decodes off the thread
  that draws, after checking the stated size (64 MB of memory at most), cuts it to 4:3 and keeps 32 MB of small pictures, the
  oldest going first. A file that gave none shows its icon until the folder is opened again or refreshed.

## Thumbnails on this computer

`src/thumbnails.rs`, for the videos among the latest pictures (window and panel popup). The thumbnail is looked
up in `$XDG_CACHE_HOME/thumbnails` as the freedesktop specification says (MD5 of the file's URI, written as COSMIC
Files writes it; `Thumb::MTime` must match). Else the installed `.thumbnailer` programs for the type are tried in
turn, one video at a time, at low priority and for 20 s at most, and the result is saved there. Without one the
video mark stays.

## Demos stay on this computer

With `HELIOGRAPH_BIND_ONLY=<address>` in its environment the daemon binds that address only, as with
`--bind-only`, and does not start when it cannot read it. The window and the panel icon pass their environment on,
so a daemon they start is held too. It announces to no one and does not use mDNS or search the network.
`tools/gui-demo.sh` exports it, and fails when anything it started listens beyond 127.0.0.1 or outlives its scene.

## Copied text

`clipboard.rs`. Four switches per paired phone, all off at first, stored in `clipboard/<id>.json`: `send` (text
copied here goes to the phone), `receive` (text from the phone goes onto this clipboard), `passwords` (send text
the source marked with `x-kde-passwordManagerHint` = `secret`). Unpairing removes them.

- `pictures`: a picture that is shared by itself (`numberOfFiles` is 1) goes onto this clipboard as a PNG. The
  notification's Copy does the same. `gallery::as_png` makes the PNG.
- The clipboard is used over the Wayland data-control protocol (`wl-clipboard-rs`, MIT OR Apache-2.0:
  ext-data-control, else wlr-data-control). It is watched once a switch is on. Text only, at most 256 KiB.
- No echoes: the daemon keeps a hash of the text on the clipboard. Text it sets for a phone is not sent back, and
  what arrives equal to what is there is left alone. What was there when watching began is not sent.
- The clipboard a phone sends on connecting (`clipboard.connect`) counts only when it is newer than the last
  change here (or than the daemon's start).
- The text is never logged.

## The list

`history.rs`, `history.json` (mode 0600): the last 50 links, texts and files sent and received on purpose, with
time, direction and device. Text the clipboard carries by itself is not in it, and neither is what a phone sends
as `kdeconnect.clipboard` (the packet is the same whether a button was tapped or not). Nothing in it is ever
opened by the daemon.

## Notifications (Android)

`notifications.rs` (daemon), `src/notify.rs` (popups). The phone's side is KDE Connect's "Notification sync".

- On connecting, on pairing, and when the switch is turned on, `kdeconnect.notification.request` asks for what the
  phone shows. It sends each as a `kdeconnect.notification`, then new and changed ones by itself, and `isCancel` for a
  removed one. There is no end marker and no answer at all from a phone without notification access: entries not sent
  again within 10 s of the request are dropped. While the phone is away its list stays.
- Title, text and conversation are kept in memory only. They are never written or logged, and D-Bus signals carry only
  "changed". `notifications/<id>.json` holds two switches (`show`, `text`, both on unless stored otherwise) and, per
  app name seen, the choice made (`popup`, `list`, `never`, or none). Unpairing removes it.
- Without a choice, a notification the phone marks silent is listed only, any other also gets a popup. The app marks
  as silent what was there before it was asked, updates that ask to alert once, and, with its option "only if the
  screen is off", everything while the phone is in use. It does not pass on a silent notification channel.
- What the phone posted before it was asked raises no popup. An unchanged one raises none again (the app sends a new
  reply id and time each time, which do not count), and one whose newest line is the reply just sent raises none.
- A popup goes through the daemon's one notification connection, without sound, replaced when the notification
  changes and closed when it is removed. With `text` off it has the app's name only. A click starts the window and
  emits `ShowNotification`.
- A reply goes to the phone's latest reply id for that notification, at most once: the entry is then `answered` until
  something new arrives in it. The protocol has no receipt, so a reply handed to a link that is dying is marked sent. The app showing the reply back is not new, once, and not
  when the words come from the sender who was answered.
- What was cleared, here or on the phone, stays readable for 24 hours, at most 100 per phone, in memory only. Only
  clearable ones are kept, the same words once. Turning notifications off, choosing `never` for the app and
  unpairing drop them.
- Removing sends `{"cancel": <id>}`; it needs the phone connected.
- Limits: 100 notifications and 200 apps per phone, 4,000 characters of text, the last 20 messages of a conversation,
  300 notifications and 6 popup alerts per 10 s. Invisible and direction-changing characters are removed; popup
  bodies are escaped.
- Icons: a payload on the phone's port, at most 256 KiB, a PNG of at most 512 px a side whose MD5 is the
  `payloadHash`; 4 MiB per phone, in memory. The app sends an icon's bytes only when it changes for a notification,
  so after a restart of the daemon some entries have none.
  Every icon that comes is read, also one that is here already or belongs to an app that is never shown: the app
  holds one of its 25 ports for it, for 10 s if nobody connects. Four are read at once; one that waits 8 s for its
  turn, or whose phone is gone by then, is given up.
- No loop: notifications of an app named "Heliograph" are dropped, and our popups carry the hint that makes KDE
  Connect on this computer keep them from phones.

## Pictures (Android)

`photos.rs` (settings, record, the check), `pictures.rs` (one copy), `sftp.rs` (the phone's files, read only).

- Off until turned on for a phone. A new pairing sets `offer` in the record, and setting the switch either way
  clears it. A record without it counts as answered.
- Turned on, only pictures and videos taken from then on are copied; "fetch the
  older ones" adds the rest and can be canceled. The status says how many are left out.
- A picture the phone gives no time or size for is counted as failed. One dated ahead of the clock is copied at
  once. The phone's clock is measured again from each answer about its files.
- While connected, every 3 minutes and at once on connecting or a change of settings: `kdeconnect.sftp.request`, then
  SFTP to the port the phone offers, on the link's own address. The host key must be the key of the paired
  certificate, and it is checked before the password is sent. Only `DCIM/Camera` of each storage is listed: at
  every connect and change of settings, when the folder's own time moved, after a check that left something to do,
  and at least every 30 minutes. An offer not answered in 30 s fails with `no-answer`; the link stays, as the app is
  silent with its file plugin off. A dead link ends by the socket's keepalive and its 60 s send timeout.
- With older pictures off, a listing removes this phone's `.part-` files that match no picture in it.
- A login the phone refuses is asked for once more: the answer may have been to an earlier request.
- A copy starts only with room for what is missing and 1 GB besides; otherwise `disk-full`.
- At most 2 files are sent to a phone at once; the rest wait and can be canceled.
- Destination: `<folder>/<year>/<month>`, from the file's time on the phone in this computer's time zone. The
  default folder is `<Pictures>/<phone name>`, with the name made safe for a folder, and `(2)` and so on when
  another phone has it.
- The folder holds a hidden marker file (`.heliograph-<phone>`), written when the folder is first chosen. Without
  it nothing is written, so a drive that is not mounted is left alone. A folder that was removed or lost its
  marker is chosen again with `SetPictureFolder`.
- A copy goes into a hidden `.part-` file and continues after an interruption. Both ends are compared, the file
  gets the phone's time, then its name. A different file with that name is never replaced (` (1)` is added); an
  identical one stands for it.
- Arrived pictures are recorded in `photos/<id>.json` beside the settings, so one deleted on the computer is not
  fetched again: by a hash of name, size and time, which decides what is fetched, and by the SHA-256 of the
  content, so that one renamed or dated anew on the phone is fetched once but not placed. The same holds for
  pictures sent from here; a send that finds the content on the phone already records nothing. "Fetch the older
  ones" into a folder that is there, has its marker and holds no year folder empties the record first. An
  unreadable record stops copying. Unpairing turns the switch off and keeps the record.

## Trust

- Identity: a random 32-hex-digit device id and a self-signed ECDSA P-256 certificate whose common name is the id,
  kept in `$XDG_CONFIG_HOME/cosmic-ext-heliograph/` (mode 0700; `device_id`, `cert.pem`, `key.pem` with mode 0600).
  Paired devices are `trusted/<id>.json` (name, type, certificate, address, routers; mode 0600). Apart from this folder, the daemon writes
  received files and pictures into their folders and reads `user-dirs.dirs`; KDE Connect's and GSConnect's folders
  are never touched.
- Verifier (`crates/core/src/tls.rs`): every handshake checks the signature with rustls' own verification, so the
  peer has to hold the private key. Then the certificate must be the pinned one (a paired device), have a given
  SHA-256 fingerprint (the QR link), or any certificate (a device that is not paired yet). The common name must be
  the device id the peer announced. A link whose certificate is not the stored one of a paired id is refused, also
  when its handshake came before the pairing.
- A device that is not paired can connect but every packet except `kdeconnect.pair` is ignored.
- Pairing (`pairing.rs`) is a table of (state, input) to (state, effects) without I/O. States: unpaired, requested
  (we asked), incoming (the phone asked), paired. A certificate is stored only by Accept (incoming) or the phone's
  answer (requested). A request that goes unanswered for 30 s ends. A request belongs to its connection: when the
  connection ends or is replaced the state goes back to unpaired.
- Verification code: first 8 hex digits, uppercase, of SHA-256 over the two SubjectPublicKeyInfo DER blobs (larger
  first) and the request's timestamp in decimal seconds. Shown as two groups of four. KDE Connect for Android shows
  the same code.
- QR link: `kdeconnect://pair?h=<ip>&p=<tcp port>&id=<device id>&fp=<SHA-256 of our certificate, lowercase hex>`.
  A phone that opens it connects to `h:p` and pins `fp`. Neither phone app does this today. `Core::connect_link` is the phone's
  side of the link; the tests use it to prove a wrong fingerprint is refused.
- While a pair request is open, a connection with the same id and another certificate is refused, so the code being
  compared cannot change its owner. `AcceptPair` takes the code that was shown and refuses when it is no longer the
  one. "Pair" does not accept a request that came in meanwhile.
- Devices that are not paired: at most 32 are connected, 8 from one address; a line is at most 64 KB; more than 6 pair
  requests a minute from one address are ignored.
- Received files go to the Downloads folder of `user-dirs.dirs`; a name with a path separator, `.`/`..` or a control character is refused; a
  taken name gets ` (1)`; at least 1 GB of the disk stays free; the file is written as a hidden `.heliograph-<random>.part` and renamed when the announced
  size has arrived.

## Packets

| Packet | Direction | What happens |
|---|---|---|
| `kdeconnect.battery` | phone to us | level 0-100 and charging state shown on the device |
| `kdeconnect.battery.request` | us to phone | sent when pairing completes and when a paired phone connects |
| `kdeconnect.ping` | both | `Pinged` signal; `Ping` method |
| `kdeconnect.clipboard`, `.clipboard.connect` | both | see "Copied text"; also the `ClipboardReceived` signal and `SendClipboard` method |
| `kdeconnect.share.request` | both | file: received into Downloads (`FileReceived`); text and links become `TextShared` and `UrlShared` signals and are never opened; `SendText` sends them |
| `kdeconnect.findmyphone.request` | us to phone | `RingPhone` method |
| `kdeconnect.notification` | phone to us | see "Notifications" |
| `kdeconnect.notification.request` | us to phone | asks for what is shown, or with `cancel` removes one |
| `kdeconnect.notification.reply` | us to phone | `ReplyNotification` method |

## D-Bus API

Session bus. Name `dev.kuiperbelt.Heliograph.Daemon`, object
`/dev/kuiperbelt/Heliograph/Daemon`, interface
`dev.kuiperbelt.Heliograph.Daemon1`. A second daemon cannot take the name (no queuing).
`res/dev.kuiperbelt.Heliograph.Daemon.service` lets the bus start the daemon on first use; the
window also starts it itself when nobody owns the name. At login `/etc/xdg/autostart` starts it with
`--if-paired`, which ends at once while no phone is paired.

| Method | Arguments | Result |
|---|---|---|
| `ListDevices` | | `aa{sv}`: per device `id`, `name`, `type` (phone, tablet, desktop...), `state` (unpaired, requested, incoming, paired), `reachable` (b), `battery` (i, -1 unknown), `charging` (b), `code` (s, empty unless a pair request is open), `serves_files` (b: the connected device offers its files; false while it is away) |
| `PairingLink` | | `s`, the `kdeconnect://pair?...` link for the QR code |
| `AcceptPair` | `s` id, `s` code | the code as shown; refused when another request is open by then |
| `Pair`, `RejectPair`, `Unpair` | `s` id | RejectPair also cancels our own request. Unpair works while the phone is away |
| `Ping` | `s` id, `s` message | |
| `RequestBattery` | `s` id | |
| `SendClipboard` | `s` id, `s` text | |
| `SendText` | `s` id, `s` text | `s` `link` or `text`, what it was sent as |
| `SendFile` | `s` id, `s` path, `s` folder | `t`, the transfer's number; `FileProgress` and then `FileSent` or `FileFailed` follow. `path` is a file or a folder; `folder` is a folder on the phone, or empty |
| `CancelSend` | `t` transfer | ends with `FileFailed` "canceled" |
| `RingPhone` | `s` id | |
| `ListPhoneFolder` | `s` id, `s` path, `b` hidden | `s` path, `as` storage roots, `aa{sv}` entries: `name` (s), `folder` (b), `size` (t), `time` (x, ms since 1970), `phone_time` (u); folders first |
| `CopyFromPhone` | `s` id, `as` paths, `s` folder, `b` hidden | `t`, the transfer's number; `FileProgress`, `FileReceived` per chosen item, then `PhoneCopyFinished`. `folder` empty is the download folder |
| `PhoneFolder` | `s` id, `b` hidden | `s` the folder here that shows the phone's storage (see "Dragging files out"); `no-fuse` without `fusermount3` or `/dev/fuse`, `mount-failed` when mounting fails |
| `PhonePreview` | `s` id, `s` path | `ay` a small picture, empty when there is none, `u` the EXIF orientation to show it with (0: the bytes say it) |
| `DeleteFromPhone` | `s` id, `a(stu)` path, size, phone_time, `b` contents | `as` deleted paths, `a(ss)` kept paths with a code |
| `RenameOnPhone` | `s` id, `s` path, `s` name | renames within the folder; nothing is replaced |
| `NewPhoneFolder` | `s` id, `s` folder, `s` name | makes a folder |
| `FetchToLook` | `s` id, `s` path | `s` the path of the read-only copy here; answers when it is complete. An error is a code of the list below, or `not-a-file` |
| `CancelLook` | `s` id | stops the phone's fetch; its call ends with `canceled` |
| `CancelCopy` | `t` transfer | ends with `PhoneCopyFinished` "canceled" |
| `Transfers` | | `aa{sv}` of what is under way, oldest first: `transfer` (t), `device` (s), `sending` (b), `name` (s: the first name), `done`, `total` (t, 0 until known), `look` (b: a `FetchToLook`), `delete` (b: a `DeleteFromPhone`) |
| `SetDownloadDir` | `s` path | where received files go: an existing absolute folder, empty for the default. Kept in `received-in.json`; the folder gets a hidden marker file (`.heliograph.received`), and while that is not there (the folder is gone, or its drive is not mounted) the default is used |
| `ClipboardSettings` | `s` id | `a{sv}`: `send`, `receive`, `passwords`, `pictures` (b), `error` (s: empty, `no-display` or `no-data-control`, i18n `clipboard-error-<code>`) |
| `SetClipboardSettings` | `s` id, `b` send, `b` receive, `b` passwords, `b` pictures | |
| `History` | | `aa{sv}`, newest first: `time` (x, ms since 1970), `device` (s), `sent` (b), `kind` (s: link, text, file), `value` (s), `failed` (b: a file that did not reach the phone), `folder` (s: the folder of the phone it was meant for, or empty) |
| `ClearHistory` | | |
| `ConnectAddress` | `s` address | "host" or "host:port" (default 1716) of a phone on the local network: sends our identity there |
| `Announce` | | sends our identity to the announce addresses now |
| `PictureSettings` | `s` id | `a{sv}`: `on` (b), `folder` (s, year and month folders go below it; before the first switch-on, the default it would get), `older` (b, older pictures are being fetched), `offer` (b, the phone was just paired and the question whether to copy is still open) |
| `SetPictureSync` | `s` id, `b` on | also answers the offer |
| `SetPictureFolder` | `s` id, `s` path | an existing folder, absolute; empty goes back to the default |
| `CheckPictures` | `s` id | looks for new pictures now |
| `FetchOlderPictures`, `CancelOlderPictures` | `s` id | fetching needs the switch on |
| `PictureStatus` | `s` id | `a{sv}`: the check under way (`busy` b, `done`, `total` u, `bytes_done`, `bytes_total` t) and the last one (`last_time` x in ms since 1970 or 0, `last_copied`, `last_failed` u, `error` s); `left_out` (u): pictures on the phone from before the switch was turned on that are not here |
| `Notifications` | `s` id | `aa{sv}`, newest first, also while the phone is away: `n` (t: this daemon's number, the same while the phone shows it), `app`, `title`, `text`, `group` (s), `conversation` (`a(ss)` sender and text, oldest first), `time` (x, ms since 1970), `silent`, `clearable`, `can_reply`, `answered` (b), `icon` (s, empty for none) |
| `ClearedNotifications` | `s` id | the same, for what was cleared in the last 24 hours |
| `ForgetCleared` | `s` id | empties that list |
| `NotificationIcon` | `s` id, `s` icon | `ay` a PNG, empty when there is none |
| `RemoveNotification` | `s` id, `t` n | removes it on the phone too; only a clearable one |
| `ClearNotifications` | `s` id | `u`, how many clearable ones were removed |
| `ReplyNotification` | `s` id, `t` n, `s` title, `s` group, `s` text | `title` and `group` as `Notifications` gave them when the reply was begun; `changed` when they differ now, so a reply never reaches another conversation under the same notification. Returns when the reply is on its way. On an error nothing was sent |
| `NotificationSettings` | `s` id | `a{sv}`: `show`, `text` (b), `apps` (`a(ss)` name and `popup`, `list` or `never`), by name |
| `SetNotificationSettings` | `s` id, `b` show, `b` text | works while the phone is away |
| `SetNotificationApp` | `s` id, `s` app, `s` choice | an app of the list; `never` drops its notifications |
| `ShowCleared` | `s` id | has the window show the cleared ones, as `ShowNotification` with n 0 |
| `TakeShownNotification` | | `s` id, `t` n: the clicked popup's, once; empty id for none, n 0 for the cleared ones |

The errors of `RemoveNotification`, `ClearNotifications` and `ReplyNotification` are, as the message:
`device is not connected`, `notification-gone`, `not-clearable`, `changed`, `no-reply`, `already-answered`, `reply-empty`,
`reply-too-long` (over 4,000 characters). Just after a phone reconnects, `can_reply` is false until it has sent the
notification again.

The picture methods need a paired device; they work while it is away. `error` is empty or one of these codes, each
with its sentence in the i18n files as `pictures-error-<code>`:

| Code | Meaning |
|---|---|
| `folder-missing` | the folder or its marker is not there |
| `folder-denied`, `disk-full`, `disk` | the folder cannot be written |
| `record` | the settings and record cannot be read or saved |
| `phone-refused` | the phone does not share its files (All files access) |
| `no-answer` | the phone did not answer the request |
| `wrong-host-key` | the file server does not have the paired phone's key |
| `connection` | the connection broke; copying continues later |
| `files-failed` | some pictures could not be copied |

The errors of `ListPhoneFolder` (as the message) and `PhoneCopyFinished`, and `folder-missing` from
`CopyFromPhone`, are these codes, each with its sentence as `phone-files-error-<code>`: `phone-refused`,
`no-answer`, `wrong-host-key`, `connection`, `outside` (not in the phone's storage), `not-found`, `denied`,
`server`, `folder-missing`, `folder-denied`, `disk-full`, `disk`, `too-many`, `files-failed`, `canceled`, and
for `DeleteFromPhone` `protected`, `changed`, `not-empty`, `bad-name`, for `RenameOnPhone` and `NewPhoneFolder` `exists`, `protected` and
`bad-name`, and for `PhoneFolder` `no-fuse` and `mount-failed`.

Properties (read only): `DeviceId`, `DeviceName`, `Fingerprint`, `DownloadDir`.

Signals: `DevicesChanged()`, `PairRequested(id, code)`, `Pinged(id, message)`, `ClipboardReceived(id, text)`,
`TextShared(id, text)`, `UrlShared(id, url)`, `FileReceived(id, path)`, `FileSent(id, name)`,
`FileFailed(id, reason)`, `LeftOut(id, count)`, `FileProgress(id, transfer, done, total, file, files)`,
`PhoneCopyFinished(id, transfer, copied, failed, error)`, `ClipboardSettingsChanged(id)`,
`HistoryChanged()`, `PictureSettingsChanged(id)`, `PictureProgress(id, done, total, bytes_done, bytes_total)`
(at each picture, and twice a second during a long one), `PicturesChecked(id, copied, failed, error)` (after every
check), `NotificationsChanged(id)`, `NotificationSettingsChanged(id)` (also when an app is seen for the first time),
`ShowNotification(id, n)` (a popup was clicked). A client refreshes `ListDevices` on `DevicesChanged`, and the
notifications on `NotificationsChanged`.

The `reason` of a failed send is a code with its sentence in the i18n files as `send-error-<code>`; a failed
receive carries a short English text.

Errors are `org.freedesktop.DBus.Error.Failed` with a short text ("unknown device", "device is not paired",
"device is not connected") or `InvalidArgs`.

## The window

A sidebar lists the paired phones with their state and battery; "Add" in its title row opens the pairing page (how
to get KDE Connect to see this computer, the phones on the network, a phone's address, and a request from either side
with its code). The QR link stays in the core and the API; the page does not show it, as neither phone app reads it. A phone's page
has its name, state, battery, "Find my phone" and two views:

- Overview: the latest pictures from the picture folder on this computer (thumbnails made off the interface thread
  and never stored), sending a link, text or files, and the recent list. A link opens only on a click, and only http
  and https.
- While pictures are not copied and the offer is answered, the five newest files of the phone's Download folder
  stand in the place of the pictures. The card is a second listing with the Files view's rows, menu, keys and
  dragging; `App::files` holds whichever of the two is on screen. It is asked for when the Overview opens, on
  Refresh, when the phone comes back, after files were sent there, and when the window gets the keyboard again (at
  most every 30 seconds), never on a timer.
- Files: the phone's storage, with copying to the computer, sending into a folder and deleting after a question.
  Folders stand first. Within each, the newest come first; a column's title, or View > Sort by, sorts by it and a
  second time turns the order around. The choice is kept. Only the rows in view are built.
- Files is a list or a grid (View menu, or the button beside the path). A folder where more than half of the files
  are pictures or videos starts as a grid, any other as a list; the choice is kept for each of the two kinds.
  Selecting, keys, the right button and sorting are the same in both; in the grid the arrows move by cell.
- A file opens for a look (see "Looking at a file") by double click, Space, Enter, or Preview in the context menu
  and the Edit menu. Ctrl+Space selects or deselects by keyboard.

The pictures of a phone that is away can be turned on and set up; the daemon keeps that until the phone is back.
A connected phone without a file server (`serves_files` false) has no Files view and no pictures.

The files on their way to one phone are one row with one Cancel and one message at the end. A chooser and a drop
name the phone they were opened on or dropped on. An incoming pair request opens the Add page, which calls
`Announce` when it opens and every 5 s while it is shown.

The phone's notifications are a card on top of the Overview, three at most without "Show all"; with it the pictures
take one row. `src/notes.rs` decides what stands there, for the window and the panel popup alike, and
`src/ui/notes.rs` draws the entries. Under the pointer and with a reply open every entry keeps its place and new ones
wait; while the pointer or typed text is below the card, it does not grow. A clicked popup is taken with
`TakeShownNotification`, at start and on `ShowNotification`.

Settings are a drawer and are saved by the daemon, except "Show in panel". The window rebuilds what it shows from the daemon on start; its
own file, `$XDG_STATE_HOME/cosmic-ext-heliograph/window.json`, holds only its size, the last phone and view, the folder
last shown of each phone, the order of the files and the list or grid choice.

## Send to phone in the file manager

`cosmic-ext-heliograph send FILE...` (`src/send.rs`) is a client of the daemon, which it starts when needed (by D-Bus
activation, else as the window does). Every word after `send` is a file. With one paired phone connected it calls
`SendFile` for each, waits until the transfers have left `Transfers`, and notifies when a call was refused, or when
all arrived and it took more than 5 s. A transfer that fails on the way is told of by the daemon, or by the window
when one is open. With several phones the window opens, or the open one is activated with the `send` action, and asks
which. With none, a notification.

The switch in Settings writes the entry `cosmic-ext-heliograph send %F` into the list of actions of COSMIC Files
(`cosmic_ext_parts::files_menu`), which edits the person's text and leaves their entries byte for byte. Files starts
it without waiting.

## The panel icon

`src/applet/`. A COSMIC panel applet, off until "Show in panel" is turned on in the window's settings. That switch
(`src/panel.rs`) adds the applet's id to the panel's lists, or takes it out of panel and dock, reading each list just
before writing it and checking it after. Nothing else writes them.

The popup shows one phone: the one chosen there, else a connected one, else the first. It has the name, state and
battery, "Find", the other phones to change to, the last four pictures from the picture folder, "Send files…",
the three newest notifications with reply, "Send what I copied" (the clipboard's text as read when the popup opened, sent with `SendText`, so that a link
arrives as a link and the sending is in the list), "Show pictures" and "Open Heliograph". With no phone paired it has
one line and "Add a phone…". The icon is dim while no phone is connected. The applet starts the daemon like the
window does. A notification says how files sent from the popup ended. The daemon shows one for each text, link or file a
phone shares, with buttons to open or copy it; files that arrive within 10 s of one another share one. It removes the panel's own Wayland sockets from the environment of what it starts.

## Not built

Messages and calls. A hint about the firewall. Choosing on which networks to look for phones.
