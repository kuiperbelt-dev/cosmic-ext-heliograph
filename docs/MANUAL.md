# Heliograph manual

Connects an Android phone to this computer over the home network: pictures, files, links, copied text and notifications. The phone
uses the free KDE Connect app.

- [Adding a phone](#adding-a-phone)
- [The window](#the-window)
- [Pictures](#pictures)
- [Downloads on the phone](#downloads-on-the-phone)
- [Sending to the phone](#sending-to-the-phone)
- [Sharing from the phone](#sharing-from-the-phone)
- [Copied text](#copied-text)
- [Phone notifications](#phone-notifications)
- [The phone's files](#the-phones-files)
- [Find my phone](#find-my-phone)
- [The panel icon](#the-panel-icon)
- [Settings](#settings)
- [Keys](#keys)
- [When something does not work](#when-something-does-not-work)
- [What it connects to](#what-it-connects-to)
- [What is kept](#what-is-kept)
- [iPhone](#iphone)

## Adding a phone

![A pairing request with its code](images/pairing.png)

1. Install **KDE Connect** on the phone, from Google Play or F-Droid.
2. Put the phone on the same network as the computer, and open KDE Connect on it.
3. Choose **+ Add** in Heliograph. The phone appears under **Phones on this network**.
4. Press **Pair**, and accept on the phone within 30 seconds. Pairing can also be started on the phone.
5. Accept only when both show the same code.

A phone that does not appear can be entered under **Phone's address**, for example `192.168.1.50`. It has to be on the
same network.

### Settings on the phone

KDE Connect has a list of plugins for each paired computer. Heliograph uses these:

| Plugin | Needed for |
|---|---|
| Filesystem access | Pictures, the Phone files page, sending files |
| Clipboard sync | Copied text |
| Share and receive | Links, text and files shared from the phone |
| Find my phone | Find my phone |
| Notification sync | [Phone notifications](#phone-notifications) |

- **Filesystem access** also asks for Android's "All files access". Without it the Phone files page says "The phone keeps its
  files closed".
- Android stops apps to save power. If the phone is often "Not connected", allow KDE Connect to run in the background
  in the phone's battery settings.
- **Find my phone needs one more switch**, which is often off and is not in KDE Connect. Turn it on now, not when the
  phone is lost: see [Find my phone](#find-my-phone).

### Removing a phone

**View > Settings > Unpair**, also while the phone is away. Pictures and files already copied stay.

## The window

![The Overview page](images/overview.png)

- The paired phones are on the left, each with its battery. F9 hides the list.
- **Overview** has the phone's [notifications](#phone-notifications), the latest pictures (or, while they are not
  copied, the [downloads on the phone](#downloads-on-the-phone)), sending, and what was sent and received.
- **Phone files** shows the phone's storage.
- Closing the window stops nothing: copying, sending and copied text go on in the background.
- Heliograph's background program starts at login once a phone is paired.
- While the window is closed, a notification says when a phone asks to pair and when files were not sent. When new
  pictures cannot be copied, one says so in any case.

**Recent** lists the last links, texts and files, in both directions. **Show all** shows up to 50. What came from the phone has **Open** or
**Copy**. Right-click a received file for **Show in Files**.

## Pictures

After pairing, the Overview asks once about pictures. **Copy new pictures** copies pictures and videos from the phone's
camera folder to this computer. **Not now** puts the [downloads on the phone](#downloads-on-the-phone) there instead.
The switch is in **View > Settings** from then on.

- They go to `Pictures/<phone name>/<year>/<month>`. **Settings > Folder** changes the first part.
- New pictures are looked for on connecting and every 3 minutes while connected. F5 looks for them at once.
- Only pictures taken after it was turned on are copied. **Settings > Older pictures > Copy all** gets the others too.
  **Cancel** beside the bar stops that.
- Copying that is interrupted goes on where it stopped when the phone is back.
- The progress shows pictures and bytes. The bar follows the bytes.
- Copying only reads from the phone.
- A picture deleted on the computer is not copied again.
- A picture already in the folder is not copied twice, and a file is never replaced.
- Only the camera folder is copied, not screenshots or pictures saved by other apps. Those are on the Phone files page.
- Copying stops while less than 1 GB would be left free on the disk.

Click a picture to open it, in Previewer if that is installed, else in your usual program. Right-click it for **Open**
and **Show in Files**.

If the picture folder is on a drive that is not connected, nothing is copied until the drive is back.

## Downloads on the phone

While pictures are not copied, the Overview shows the five newest files in the phone's Download folder, with size and
date. Folders are not listed.

- Double click a file to look at it. Right-click it to copy it to the computer, rename it or delete it.
- Drag files into your file manager to copy them.
- **All files** opens the Download folder on the Phone files page.
- The list is read when the Overview opens, when the phone comes back, after sending to Download, and when you come
  back to the window (at most every 30 seconds). F5 reads it again.

## Sending to the phone

Under **Send to phone** on the Overview:

- **A link or text**: type or paste it and press **Send**. A link arrives as a notification to tap. A text is put on the
  phone's clipboard.
- **Files**: drop them on **Drop files here**, or press **Choose files…**.
- **Folders**: drop them like files, or use **File > Send folder…**.

Where files go:

| What | Where on the phone |
|---|---|
| Pictures and videos | The camera album, by the date they were taken |
| Other files | Download |
| Anything sent from the Phone files page | The folder that is open there |

- A picture that is already in the camera album is not sent again, whatever its name.
- A file with a name that is taken gets a number. Nothing on the phone is replaced.
- A folder arrives in Download, or in the folder open under **Phone files**, with its subfolders, empty ones too.
  A name that is taken gets a number: nothing is added to a folder that is on the phone. Pictures in it stay in it.
- Links, special files and files that cannot be read or change while they are sent are left out of a folder, and
  Heliograph says how many.
- Sending a folder needs file access for KDE Connect on the phone.
- A folder that was canceled keeps the complete files. **Send again** sends all of it, under a new name.
- Two files are sent at a time. **Cancel** stops all that are waiting for that phone.
- A file that did not reach the phone stays under **Recent** as "Not sent", with **Send again**.

### From the file manager

Turn on **Settings > Send to phone in the file manager's menu**, then right-click files or folders in COSMIC Files and
choose **Send to phone**.

- With one phone connected they are sent at once, without a window.
- With several, Heliograph asks which.
- A notification says when nothing could be sent, and when sending took more than a few seconds.
- The switch is off at first, because it changes the list of actions in Files. Turning it off removes only
  Heliograph's entry.
- The switch is gray when that list cannot be read.
- **Turn it off before uninstalling Heliograph.** Uninstalling cannot remove the entry.

From a terminal, `cosmic-ext-heliograph send FILE...` does the same.

A name with a line break in it cannot be sent: the phone's storage does not allow one.

## Sharing from the phone

In any app on the phone, use Android's **Share**, choose **KDE Connect**, then this computer.

- **Links and text** appear in a notification and under **Recent**, which has **Open** and **Copy**.
- **Files** go to Downloads, or to the folder chosen in **Settings > Received files**. The notification opens the file,
  or the folder when several arrive together. For a program or a package it opens the folder, never the file.
- **A picture** has **Copy** under **Recent**, which puts the picture itself on the clipboard, ready to paste. So has
  the right-click menu of every picture on the Overview. To have it done for you, turn on
  **Settings > Copy shared pictures**: a picture shared by itself is then copied when it arrives, several at once are
  not.
- COSMIC shows no buttons on notifications. A click opens what was shared, or copies it when it is plain text.
- Nothing is opened until you press it.

## Copied text

**Share copied text** on the Overview is the switch for both directions. Settings has one for each.

**From the computer to the phone**: copy, then paste on the phone.

**From the phone to the computer**: copy on the phone, swipe down, and press **Send Clipboard** in KDE Connect's
notification. Then paste on the computer. Android does not let KDE Connect read the clipboard by itself.

- Only text, up to 256 KB. Pictures go by [sharing](#sharing-from-the-phone).
- Text copied before the switch was turned on is not sent.
- Passwords copied from a password manager are left out when the manager marks them as passwords. **Settings > Leave out
  passwords** changes that.
- Copied text is not listed under Recent.

## Phone notifications

![Notifications stacked by app, with one stack open](images/notifications.png)

What the phone shows also appears on the computer, without sound. A click on a popup opens Heliograph at that
notification, ready for a reply where one is possible. When a notification is removed on the phone, it goes here too.

- **Overview** stacks them by app, above the pictures: the newest of each, for the three apps with the newest. **Show
  all** shows every app.
- A number on the right, such as **4**, is how many that app has. A click on it or on the words opens the stack, and
  another closes it. **Clear these** clears an open stack.
- **Reply** opens a line under the message. Enter sends it. If it cannot be sent, what you typed stays and a line says why.
- Some apps use one notification for all chats. If it turns into another conversation while you type, **Send** turns
  gray; press **Reply** again to answer the new one.
- The cross clears a notification, on the phone too. On a closed stack it clears all of that app's. **Clear all** clears
  all that are listed, also behind **Show all**. Some cannot be cleared, and have no cross.
- **View > Recently cleared** (Ctrl+H, or the clock above the list) has what was cleared in the last 24 hours, here or
  on the phone, to read again. It is not saved to disk and is gone when the computer restarts. **Empty list**
  empties it at once.
- Right-click a notification for **Only list this app** and **Never show this app**.
- The [panel icon](#the-panel-icon) shows the same three apps, with an arrow for **Reply**.
- While the pointer is on the list, or a reply is open, new notifications wait, so that nothing moves. The list also
  does not grow while the pointer is below it or text stands in **Link or text**.

**View > Settings** has the switches: **Show phone notifications**, **Show the text in popups** (off: only the name of
the app), and for each app **Popup**, **List only** or **Never**. An app appears there after its first notification.

The phone has to allow this once:

1. In KDE Connect, open this computer.
2. Tap **Some Plugins need permissions to work**, then **Notification sync**, then **Open settings**.
3. Turn on notification access for KDE Connect.

The notifications appear within about a minute. Without the permission nothing arrives, and nothing says so.

- Silent notifications get no popup.
- A popup stays for 5 seconds, COSMIC's limit, and then moves to COSMIC's notification list. For 8 seconds, put
  `Some(8000)` into the file `~/.config/cosmic/com.system76.CosmicNotifications/v1/max_timeout_normal`.
- In KDE Connect, **Plugin settings > Notification sync** chooses which apps are sent. With its option **Send
  notifications only if the screen is off**, there is no popup while the phone is in use.
- Notification texts are not stored on the computer.

## The phone's files

![Files chosen on the phone](images/files.png)

The page opens in Download the first time, later in the folder shown last. The path above the list leads back up to
**Phone storage**.

- **Preview** (double-click, Space or Enter) opens a file to look at, without copying it to a folder of yours. It opens
  in Previewer if that is installed and shows that kind of file, else in your usual program for it. The copy it opens
  is read-only and is removed later. Programs and app packages have no preview.
- **Copy to computer** (Ctrl+S) copies what is selected to Downloads, folders with everything in them.
- **Drag** files and folders into your file manager to copy them there. A selected one brings the whole selection.
- **Copy from computer…** sends files into the folder that is open. So does dropping files on the list,
  which lights up while they are held over it. **File > Copy folder from computer…** does it for folders.
- **Search**: press Ctrl+F or just type a name. Only matching names in the folder that is open stay in the list;
  capitals and accents do not matter. Selecting, copying and deleting act on what is listed. Esc shows all again.
- **Rename…** (F2) renames the selected file or folder. **New folder…** (Ctrl+Shift+N) makes one in the folder that
  is open. A name that is already there is refused, so nothing is replaced. If the connection drops during a change of
  case only, the file may be left as `(renaming)` and its old name.
- **Delete…** (Delete) removes what is selected from the phone, after asking.
- Right-click for the same choices.
- Click a column's title to sort by it, and again to turn the order around. **View > Sort by** does the same.
- **View > List** and **Grid** change the layout. Folders with mostly pictures start as a grid.
- In the grid, pictures and videos under DCIM show their date; rest the pointer on it for the name.
- Hidden files are not shown.

Before deleting:

- **There is no trash on the phone and no undo.**
- A file that has changed since it was listed is kept.
- The phone's own folders, such as DCIM, Download and Android, cannot be deleted or renamed. **Delete** is gray for them.
- A deleted folder takes everything in it along.
- A long deletion counts files and folders, with **Cancel**. What is deleted by then stays deleted.

## Find my phone

**Find my phone** makes the phone ring at full volume, also when it is set to silent. **Found it** on the phone stops it.

**Allow it first, on Android 14 and later.** Without this, a phone whose screen is off shows only a notification, and
does not ring until that is tapped.

1. Open Android's own **Settings** and search for "full screen". It is also under Apps > Special access. The name
   differs by phone.
2. Open the list of apps and turn on **KDE Connect**.

- KDE Connect asks Android for this, but the Play Store turns it off when it installs an app that is not for calls or
  alarms. Heliograph cannot see that it is off.
- Many other apps in that list can be on. They may have been installed before Google made this rule.
- **A folded flip phone stays silent** the first time when its screen is off, even with the switch on: only the outside
  screen lights up. Press **Find my phone** again about two seconds later, and it rings. Tried with a Galaxy Z Flip7. KDE
  Connect has an [open report](https://bugs.kde.org/show_bug.cgi?id=498746) about it.
- To stop the ringing, unlock the phone and tap the notification. While the phone is folded and locked it cannot be
  stopped. KDE Connect decides this, not Heliograph.
- Do Not Disturb on the phone can also keep it from ringing.
- Try it once with the screen off, and folded if it folds, before you need it.
- The phone has to be connected, so this works at home and not when it was left somewhere else.

## The panel icon

![What the panel icon shows](images/panel.png)

**Settings > Show in panel** adds an icon to the COSMIC panel. It is dim while no phone is connected.

A click on it shows:

- the phone, its battery and **Find**
- the newest [notifications](#phone-notifications) of three apps, with an arrow to reply and a cross to clear
- the last four pictures
- **Send files…**
- **Send what I copied**, when there is text on the clipboard: sends it once, without turning on Share copied text
- **Show pictures**, when pictures are copied from this phone
- **Recently cleared**, when something was cleared in the last 24 hours: opens the window with that list
- **Open Heliograph**

With several phones it shows one, and the others to change to.

## Settings

![Settings](images/settings.png)

**View > Settings** (Ctrl+,). Pictures, copied text and notifications are set for the selected phone.

| Setting | What it does |
|---|---|
| Copy new pictures | Copies pictures and videos from now on |
| Folder | Where pictures go |
| Older pictures | Copies those from before it was turned on |
| Send copied text | Computer to phone |
| Receive copied text | Phone to computer |
| Leave out passwords | Keeps marked passwords on the computer |
| Copy shared pictures | Puts a single shared picture on the clipboard |
| Show phone notifications | Shows them on this computer |
| Show the text in popups | Off: a popup names only the app |
| Apps | Popup, List only or Never, for each app |
| Received files | Where shared files go |
| Show in panel | Adds or removes the panel icon |
| Send to phone in the file manager's menu | Adds or removes the entry in COSMIC Files |
| Unpair | Removes the phone |

## Keys

**View > Keyboard shortcuts** (Ctrl+?) has the full list.

| Key | |
|---|---|
| Ctrl+N | Add a phone |
| Ctrl+1, Ctrl+2 | Overview, Phone files |
| Ctrl+H | Recently cleared notifications |
| F5 | Refresh |
| F9 | Sidebar |
| Ctrl+, | Settings |
| Ctrl+Q | Quit the window |

On the Phone files page:

| Key | |
|---|---|
| Arrows, Home, End, Page Up, Page Down | Move |
| Shift with an arrow | Select more |
| Space | Preview |
| Ctrl+Space | Select or deselect |
| Ctrl+F, or type a name | Search |
| F2 | Rename |
| Ctrl+Shift+N | New folder |
| Ctrl+A | Select all |
| Enter | Open folder, or preview a file |
| Alt+↑, Backspace | Folder above |
| Ctrl+S | Copy to computer |
| Delete | Delete |
| Esc | Clear the search, then deselect |

## When something does not work

**The phone does not appear when adding it**

- Open KDE Connect on the phone and leave it open.
- Both have to be on the same network. Guest networks often keep devices apart.
- KDE Connect can be limited to trusted networks. It then says "Not on a trusted network".
- A firewall on the computer has to let in TCP and UDP ports 1716 to 1764. On Fedora, turn on its **kdeconnect**
  service: `sudo firewall-cmd --permanent --add-service=kdeconnect`, then `sudo firewall-cmd --reload`. With ufw:
  `sudo ufw allow 1716:1764/tcp` and `sudo ufw allow 1716/udp`.
- Enter the phone's address instead.

**The phone is often "Not connected"**

- Open KDE Connect on the phone. It connects within a few seconds.
- Allow it to run in the background in the phone's battery settings.

**"The phone keeps its files closed"**

- In KDE Connect, open this computer, turn on **Filesystem access** and allow All files access.

**New pictures do not arrive**

- They can take a few minutes. A long video arrives when all of it is copied.
- Look at the Overview: it says what went wrong last time.
- Pictures that other apps save outside the camera folder are not copied.

**Phone notifications do not appear**

- Check notification access: see [Phone notifications](#phone-notifications).
- **Notification sync** has to be on in KDE Connect.

**Find my phone does not ring**

- With the screen off, it needs a switch in Android's Settings that is often off, even when KDE Connect has every
  permission it asked for. See [Find my phone](#find-my-phone), or press **Not ringing?** in the message.
- A folded phone rings only when you press it twice, about two seconds apart.
- Do Not Disturb on the phone can keep it silent.

**Copied text does not arrive on the phone**

- Copy it again. Text from before the switch was turned on is not sent.
- **Clipboard sync** has to be on in KDE Connect.

**Copied text does not arrive on the computer**

- Press **Send Clipboard** on the phone after copying.

**KDE Connect is also installed on the computer**

- Quit it. Both listen on the same ports, and the phone sees two computers.

## What it connects to

- Only to phones on the local network. There is no account, no server on the internet and no statistics.
- The connection is encrypted. Pairing stores the phone's certificate, and only that phone is accepted afterwards.
- A device that is not paired can ask to be paired, and nothing else.
- Files go over SFTP to a server that KDE Connect runs on the phone.

## What is kept

| Where | What |
|---|---|
| `~/.config/cosmic-ext-heliograph` | This computer's key, the paired phones, their settings, the last 50 items under Recent, and which pictures were copied |
| `~/.local/state/cosmic-ext-heliograph` | Window size, the last page and folder |
| `~/.cache/cosmic-ext-heliograph` | Files opened with Preview, removed later |
| `~/.config/cosmic/com.system76.CosmicFiles/v1/context_actions` | The entry in the menu of COSMIC Files, while it is turned on |
| `~/.config/cosmic-ext-heliograph/notifications` | Per phone: the notification switches, and app names with their choice. Never the texts |
| The system log | Counts, times and what went wrong. No names, texts or addresses |

- Copied text is not stored. Texts sent or shared on purpose are, as part of Recent.
- Deleting the first folder unpairs all phones. Heliograph then no longer knows which pictures it has copied.

## iPhone

KDE Connect for iPhone can be paired, but Heliograph has not been tested with one. iPhone apps cannot offer the phone's
pictures and files, so there is no Phone files page and no copying of new pictures.
