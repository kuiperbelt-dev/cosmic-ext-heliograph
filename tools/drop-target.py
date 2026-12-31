"""A window for the demo that takes a `text/uri-list` as a file manager does, and copies what it names.

usage: drop-target.py DEST    in a virtual desktop only
Each drop goes into DEST/1, DEST/2 and so on; DEST/N.done holds the addresses and appears when the copies are
made, or says why one failed.
"""
import os, shutil, sys, threading, time, urllib.parse

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk  # noqa: E402

dest = sys.argv[1]
drops = 0


def say(text):
    print(time.strftime("%H:%M:%S"), "drop-target:", text, flush=True)


def take(into, data):
    lines = [x for x in data.decode().split("\r\n") if x]
    result = "\n".join(lines) + "\n"
    try:
        for line in lines:
            path = urllib.parse.unquote_to_bytes(urllib.parse.urlparse(line).path)
            name = os.path.basename(path)
            out = os.path.join(os.fsencode(into), name)
            if os.path.isdir(path):
                shutil.copytree(path, out)
            else:
                shutil.copy2(path, out)
    except (OSError, shutil.Error) as e:
        result += f"failed: {e}\n"
    with open(into + ".part", "w") as f:
        f.write(result)
    os.rename(into + ".part", into + ".done")
    say("copied")


def on_drop(_target, drop, _x, _y):
    say("offered " + " ".join(drop.get_formats().get_mime_types() or []))

    def read(_source, result):
        stream, _mime = drop.read_finish(result)
        out = Gio.MemoryOutputStream.new_resizable()

        def spliced(_o, res):
            global drops
            out.splice_finish(res)
            data = out.steal_as_bytes().get_data()
            drop.finish(Gdk.DragAction.COPY)
            drops += 1
            into = os.path.join(dest, str(drops))
            os.makedirs(into)
            threading.Thread(target=take, args=(into, data)).start()

        flags = Gio.OutputStreamSpliceFlags.CLOSE_SOURCE | Gio.OutputStreamSpliceFlags.CLOSE_TARGET
        out.splice_async(stream, flags, GLib.PRIORITY_DEFAULT, None, spliced)

    drop.read_async(["text/uri-list"], GLib.PRIORITY_DEFAULT, None, read)
    return True


def activate(app):
    window = Gtk.ApplicationWindow(application=app, title="drop-target")
    window.set_child(Gtk.Label(label="Drop files here"))
    formats = Gdk.ContentFormats.new(["text/uri-list"])
    target = Gtk.DropTargetAsync.new(formats, Gdk.DragAction.COPY)
    target.connect("drop", on_drop)
    window.add_controller(target)
    window.present()


app = Gtk.Application(application_id="dev.kuiperbelt.DropTarget", flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", activate)
app.run([])
