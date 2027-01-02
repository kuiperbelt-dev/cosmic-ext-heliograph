# Heliograph changelog

## 0.5.0 (2027-01-01)

- View > Recently cleared (Ctrl+H) lists the notifications cleared in the last 24 hours. The panel popup has it too.
- The panel popup is shorter: a number beside the app opens its stack, messages have two lines, and what cannot be used
  is left out.
- White app icons stand on a dark tile, so they can be seen on a light theme.
- Notifications that came without their text, such as Reddit's, now show it where the phone sends it.
- Popups of phone notifications stay longer: 5 seconds instead of 3, or up to 8 where COSMIC allows it.
- The cross of a closed stack of notifications clears the whole stack.
- Files dragged out of the phone's list can also go into apps that are shut off from your files, such as many from
  Flathub. A text field gets their names.
- A picture dragged out of the phone's list shows as a small copy on the pointer.

## 0.2.0 (2027-01-01)

- The phone's notifications appear on the computer. Allow notification access for KDE Connect on the phone first.
- The Overview and the panel icon list them, stacked by app. Reply to messages there, or clear notifications on the phone too.
- A click on a popup opens that message, ready for a reply.
- Choose for each app of the phone: popup, list only, or never. It's in Settings, or right-click a notification.
- Send files and folders from COSMIC Files: turn on "Send to phone in the file manager's menu" in Settings.
- Send whole folders to the phone: drop them on the window, or use the File menu.
- New command: `cosmic-ext-heliograph send FILE...`.
- Search the phone's folder: press Ctrl+F or just type a name.
- Rename files and folders on the phone, and make new folders.
- While pictures are not copied, the Overview shows the five newest files in the phone's Download folder.
- A newly paired phone is asked once about copying pictures. Later the switch is in Settings.
- The tab "Files" is now "Phone files". Pictures in its grid show their date.
- Deleting many things on the phone shows how far it is and can be canceled.
- A file list that refreshes while you click or drag waits, so another file never takes the place of yours.
- A file or folder whose name is taken gets (1), then (2), instead of starting at (2).
- A fake announcement in your phone's name no longer holds up the connection to the real phone.

## 0.1.0 (2026-12-30)

First version. It works with the KDE Connect app on an Android phone.

- Copies new pictures and videos from the phone to a folder on your computer, sorted by year and month. The older ones too, if you want.
- Copied text can be pasted on the other device, with a switch for each direction. Marked passwords stay on the computer.
- Sends files, links and text to the phone. Pictures go into its camera album, and never twice.
- Receives what you share from the phone. A shared picture can go straight to the clipboard.
- Shows the phone's files as a list or a grid, with thumbnails: look at them, copy them, drag them into your file manager, or delete them.
- Makes the phone ring when you can't find it.
- An icon for the panel with the phone's battery, its last pictures, and buttons to send files or find it.
- Pairs by a code that both screens show. Several phones can be paired.
