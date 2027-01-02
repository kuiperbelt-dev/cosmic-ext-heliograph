phones = Phones
add = Add

status-connected = Connected
status-connected-battery = Connected, { $percent }%
head-connected-battery = Connected, battery { $percent }%
status-away = Not connected
status-not-paired = Not paired
status-requested = Waiting for the phone
status-incoming = Pairing request
head-away = Not connected. Open KDE Connect on the phone
away-hint = Open KDE Connect on the phone. If this happens often, allow it to run in the background in the phone's battery settings.
not-with-this-phone = Not available with this phone

add-title = Add a phone
connect-step-1 = Install KDE Connect on your Android phone.
connect-step-2 = On the same Wi-Fi, open it, pick this computer and tap Pair.
connect-step-2-named = On the same Wi-Fi, open it, pick “{ $computer }” and tap Pair.
nearby-title = Phones on this network
nearby-none = Looking for phones. Open KDE Connect on yours.
nearby-none-long = No phone found yet. Phone and computer must be on the same Wi-Fi, and not on a guest network.
more-help = More help
address-title = Phone's address
address-hint = 192.168.1.50
address-enter = Connect

pair = Pair
cancel = Cancel
accept = Accept
reject = Reject
unpair = Unpair

wants-to-pair = { $name } wants to pair
wants-to-pair-hint = Open Heliograph to answer.
pairing-title = Pairing with { $name }
pairing-requested = If the phone shows the same code, accept there within 30 seconds.
pairing-incoming = Accept only if the phone shows the same code.

overview = Overview
files = Phone files
find-phone = Find my phone
ringing = Ringing { $name }
not-ringing = Not ringing?
not-ringing-title = The phone stays silent?
not-ringing-body =
    Android needs a permission for this. On the phone, open Settings, search for “full screen”, open the list of apps and turn on KDE Connect.

    Until then, a phone whose screen is off only shows a notification.

pictures = Pictures
copy-new-pictures = Copy new pictures
not-now = Not now
downloads-title = Downloads on the phone
all-files = All files
pictures-go-to = New pictures go to { $folder }
show-in-files = Show in Files
pictures-none = No new pictures yet
pictures-none-away = No pictures yet
pictures-not-copied = New pictures are not being copied
pictures-copying = Copying { $done } of { $total }, { $size } of { $all }
last-today = Last one today, { $time }
last-yesterday = Last one yesterday, { $time }
last-date = Last one { $date }

send-to-phone = Send to phone
link-or-text = Link or text
send = Send
drop-files = Drop files here
choose-files = Choose files…
share-copied = Share copied text
share-copied-hint = Copy on one, paste on the other
share-copied-from-phone = On the phone: swipe down, Send Clipboard
choose-files-title = Send to phone
choose-folder-title = Choose a folder
sending = Sending { $name }
copying-from-phone = Copying { $name }
copying-count = Copying { $at } of { $total }
preview-coming = Opening { $name }
no-preview = No preview for this kind of file
link-sent = Link sent
text-sent = Text sent
sent = { $name } sent
shared-from = From { $name }
notification-from = { $app }, { $phone }
picture-copied = { $name }, copied
files-shared = { $count ->
    [one] 1 file
   *[other] { $count } files
}
files-sent = { $count ->
    [one] 1 file sent
   *[other] { $count } files sent
}
send-partly = { $sent } sent, { $failed } could not be sent
sending-count = Sending { $at } of { $total }
copied = Copied
picture-not-copied = The picture could not be copied

notifications = Notifications
clear = Clear
clear-all = Clear all
clear-these = Clear these
clear-count = Clear { $count }
menu-cleared = Recently cleared
cleared-kept = The last 24 hours, not saved to disk
cleared-forget = Empty list
cleared-none = Nothing cleared in the last 24 hours
more-of-app = { $count } more
reply = Reply
answered = Answered
newer-message = New: { $text }
note-app-time = { $app }, { $time }
reply-other-conversation = This is another conversation now. Press Reply to answer it.
reply-not-sent = Your reply was not sent. { $reason }
app-list-only = { $app }: list only, no popups
notifications-show = Show phone notifications
notifications-text = Show the text in popups
notifications-text-off = Off: only the name of the app
notifications-apps = Apps
notifications-popup = Popup
notifications-list = List only
notifications-never = Never
notifications-appears = An app appears here after its first notification.
notifications-allow = None yet? In KDE Connect on the phone, open this computer and allow Notification sync.
notification-list-app = Only list this app
notification-never-app = Never show this app
notification-error-gone = That notification is no longer on the phone.
notification-error-not-clearable = That notification cannot be cleared.
notification-error-no-reply = That notification cannot be answered now.
notification-error-answered = It has been answered already.
notification-error-empty = Write a reply first.
notification-error-long = The reply is too long.

recent = Recent
recent-none = Nothing sent or received yet
show-all = Show all
show-fewer = Show fewer
open = Open
copy = Copy
from-the-phone = From the phone, { $when }
to-the-phone = To the phone, { $when }
not-sent = Not sent, { $when }
send-again = Send again
files-not-sent = { $count ->
    [one] A file was not sent
   *[other] { $count } files were not sent
}
file-not-received = A file did not arrive

when-today = Today, { $time }
when-yesterday = Yesterday

phone-storage = Phone storage
copy-from-computer = Copy from computer…
delete = Delete
delete-needed = The phone needs this folder
copy-count-to-computer = Copy { $count } to computer
drag-items = { $count } items
column-name = Name
column-size = Size
column-changed = Changed
loading = Loading…
deleting = Deleting…
deleting-count = Deleting { $at } of { $total }
delete-stopped = { $count ->
    [0] Deleting stopped, nothing was deleted
    [one] Deleting stopped, 1 item deleted
   *[other] Deleting stopped, { $count } items deleted
}
left-out = { $count ->
    [one] 1 item was left out: a link, a special file or one that could not be read
   *[other] { $count } items were left out: links, special files or files that could not be read
}
folder-empty = Empty folder
no-results = No results
search-placeholder = Search this folder
rename-title = Rename
rename = Rename
new-folder-title = New folder
create = Create
name-label = Name
name-slash = A name cannot contain / or \
name-dots = This name is not allowed
name-long = This name is too long
files-away = Files show when the phone is connected
try-again = Try again
copy-done = { $count ->
    [one] 1 item copied to { $folder }
   *[other] { $count } items copied to { $folder }
}
copy-partly = { $copied } copied, { $failed } could not be copied
copy-broke = { $count ->
    [one] 1 file was copied, the rest was not. { $reason }
   *[other] { $count } files were copied, the rest was not. { $reason }
}
deleted = { $count ->
    [one] 1 item deleted
   *[other] { $count } items deleted
}
kept-title = Not deleted
kept-line = { $name }: { $reason }
and-more = { $count } more

delete-files-title = { $count ->
    [one] Delete 1 file from the phone?
   *[other] Delete { $count } files from the phone?
}
delete-folders-title = { $count ->
    [one] Delete 1 folder from the phone?
   *[other] Delete { $count } folders from the phone?
}
delete-items-title = Delete { $count } items from the phone?
delete-body = { $names } can't be restored.
delete-body-folders = { $count ->
    [one] { $names } can't be restored. What is in the folder is deleted too.
   *[other] { $names } can't be restored. What is in the folders is deleted too.
}
names-and = { $names } and { $last }
names-and-more = { $names } and { $count } more

unpair-title = Unpair { $name }?
unpair-body = Pairing again needs the phone.

settings-title = Settings
folder = Folder
change = Change…
older-pictures = Older pictures
only-on-phone = { $count ->
    [one] 1 older picture is only on the phone
   *[other] { $count } older pictures are only on the phone
}
copy-all = Copy all
send-copied = Send copied text
send-copied-hint = What you copy here can be pasted on the phone
receive-copied = Receive copied text
leave-out-passwords = Leave out passwords
copy-shared-pictures = Copy shared pictures
copy-shared-pictures-hint = A single picture shared from the phone can be pasted here
received-files = Received files

close = Close
shortcuts-title = Keyboard shortcuts
about-comments = Android phone companion
source-code = Source code
send-feedback = Send feedback

find = Find
send-what-copied = Send what I copied
show-pictures = Show pictures
open-app = Open { $name }
no-phone = No phone added
show-in-panel = Show in panel
files-menu = Send to phone in the file manager's menu
files-menu-unreadable = The list of actions in Files cannot be read
files-menu-failed = The menu in Files could not be changed
send-to-which = Send to which phone?
send-no-phone = No phone is connected
sent-to = Sent to { $phone }
panel-failed = The panel could not be changed

menu-file = File
menu-edit = Edit
menu-view = View
menu-add-phone = Add a phone…
menu-send-files = Send files…
menu-send-folder = Send folder…
menu-copy-folder-from-computer = Copy folder from computer…
menu-quit = Quit
menu-select-all = Select all
menu-copy-to-computer = Copy to computer
menu-preview = Preview
menu-delete = Delete…
menu-search = Search…
search-tooltip = Search… (Ctrl+F)
menu-rename = Rename…
menu-new-folder = New folder…
menu-sidebar = Sidebar
menu-refresh = Refresh
menu-sort = Sort by
view-list = List
view-grid = Grid
menu-settings = Settings…
menu-shortcuts = Keyboard shortcuts…
menu-about = About { $name }

key-open = Open folder
key-up = Folder above
key-previous = Previous file
key-next = Next file
key-first = First file
key-last = Last file
key-page-up = Page up
key-page-down = Page down
key-extend-previous = Select up
key-extend-next = Select down
key-pick = Select or deselect
key-left = Previous in the grid
key-right = Next in the grid
key-extend-left = Select back
key-extend-right = Select forward
key-escape = Close what is open, or deselect

starting = Starting…
service-lost = The phone service is not running
service-retrying = Trying to start it again
not-connected = The phone is not connected
call-failed = That did not work
address-bad = That is not an address
address-outside = That address is not on this network
address-no-answer = No phone answered at { $address }
pairing-no-answer = The phone was not paired. It did not accept, or did not answer in time.
pairing-ended = The pairing request ended
pairing-changed = The pairing request has changed. Compare the codes again.
open-gone = It is no longer there
refused-title = The phone keeps its files closed
phone-refused = Allow file access: in KDE Connect on the phone, turn on Filesystem access and allow All files access.

# Why the last check of a phone's pictures did not get everything, one per code of PictureStatus.
pictures-error-folder-missing = The picture folder is not there. Connect its drive, or choose the folder again.
pictures-error-folder-denied = The picture folder cannot be written to.
pictures-error-disk-full = The disk with the picture folder is full.
pictures-error-disk = The picture folder's disk reported an error.
pictures-error-record = The list of copied pictures cannot be read or saved, so nothing is copied.
pictures-error-no-answer = The phone did not answer. Open KDE Connect on it.
pictures-error-wrong-host-key = The phone's file server is not the paired phone, so nothing was copied.
pictures-error-connection = The connection broke while copying. It carries on when the phone is back.
pictures-error-files-failed = Some pictures could not be copied.

# Why copied text cannot be synced, one per code of ClipboardSettings.
clipboard-error-no-display = The desktop's clipboard cannot be reached.
clipboard-error-no-data-control = This desktop does not let background programs use the clipboard, so copied text cannot be synced.

# Why a file did not reach the phone, one per code of FileFailed.
send-error-no-answer = The phone did not answer. Open KDE Connect on it.
send-error-wrong-host-key = The phone's file server is not the paired phone, so nothing was sent.
send-error-connection = The connection to the phone broke.
send-error-no-download-folder = The phone has no Download folder to write to.
send-error-denied = The phone did not allow the file to be written.
send-error-server = The phone could not save the file. It may be out of space.
send-error-source = The file cannot be read.
send-error-source-changed = The file changed while it was being sent.
send-error-too-many-names = The phone already has too many files with this name.
send-error-too-many = The folder holds too many files to send at once.
send-error-canceled = Sending was canceled.
send-error-not-a-file = Only files can be sent.
send-error-cannot-receive = The phone cannot receive files.
send-error-outside = That folder is not in the phone's storage.
send-error-no-folder = That folder is not on the phone.

# Why the phone's files could not be listed, copied or deleted, one per code of ListPhoneFolder,
# CopyFromPhone, PhoneCopyFinished and DeleteFromPhone.
phone-files-error-no-answer = The phone did not answer. Open KDE Connect on it.
phone-files-error-wrong-host-key = The phone's file server is not the paired phone, so nothing was read.
phone-files-error-connection = The connection to the phone broke.
phone-files-error-outside = That is not in the phone's storage.
phone-files-error-not-found = That is no longer on the phone.
phone-files-error-denied = The phone did not allow it.
phone-files-error-server = The phone could not do it.
phone-files-error-folder-missing = The folder to copy into is not there.
phone-files-error-folder-denied = The folder cannot be written to.
phone-files-error-disk-full = The disk is full.
phone-files-error-disk = The disk reported an error.
phone-files-error-too-many = There are too many files or folders to copy at once.
phone-files-error-files-failed = Some files could not be copied.
phone-files-error-canceled = Copying was canceled.
phone-files-error-no-fuse = Dragging needs fusermount3. Install the fuse3 package.
phone-files-error-mount-failed = Dragging did not work: the phone's folder could not be made on this computer.
phone-files-error-protected = This is one of the phone's own folders, which cannot be deleted.
phone-files-error-changed = It changed on the phone after it was listed, so it was kept.
phone-files-error-not-empty = The folder is not empty.
phone-files-error-bad-name = Its name cannot be handled.
phone-files-error-exists = A file or folder with this name is already there.
