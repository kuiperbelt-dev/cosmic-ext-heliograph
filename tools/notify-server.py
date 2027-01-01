#!/usr/bin/env python3
"""A notification service for the demos' virtual desktop, which has none. It draws nothing. A file
named `click` in the folder given clicks the newest notification, as a person would its popup."""

import os
import sys

from gi.repository import Gio, GLib

NAME = "org.freedesktop.Notifications"
PATH = "/org/freedesktop/Notifications"
XML = f"""<node><interface name="{NAME}">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/>
<arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/>
<arg type="a{{sv}}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
</interface></node>"""

click = os.path.join(sys.argv[1], "click")
last = 0
bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def call(_bus, _sender, _path, _interface, method, args, invocation):
    global last
    if method == "Notify":
        last = args[1] or last + 1
        print("notify-server: a notification", flush=True)
        invocation.return_value(GLib.Variant("(u)", (last,)))
    elif method == "GetCapabilities":
        invocation.return_value(GLib.Variant("(as)", (["actions", "body"],)))
    else:
        invocation.return_value(None)


def watch():
    if os.path.exists(click):
        os.remove(click)
        bus.emit_signal(None, PATH, NAME, "ActionInvoked", GLib.Variant("(us)", (last, "default")))
    return True


bus.register_object(PATH, Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], call)
Gio.bus_own_name_on_connection(bus, NAME, Gio.BusNameOwnerFlags.NONE, None, None)
GLib.timeout_add(100, watch)
print("notify-server: ready", flush=True)
GLib.MainLoop().run()
