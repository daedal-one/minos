# Run inside a sandbox: ask the portal for a file, print the path the app is given.
import sys
from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()


def response(connection, sender, path, interface, signal, parameters):
    code, results = parameters.unpack()
    print(Gio.File.new_for_uri(results["uris"][0]).get_path() if code == 0 else f"refused {code}")
    loop.quit()


bus.signal_subscribe(None, "org.freedesktop.portal.Request", "Response", None, None,
                     Gio.DBusSignalFlags.NONE, response)
options = {"current_name": GLib.Variant("s", "saved.txt")} if sys.argv[1] == "SaveFile" else {}
bus.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
              "org.freedesktop.portal.FileChooser", sys.argv[1],
              GLib.Variant("(ssa{sv})", ("", "test", options)), None, Gio.DBusCallFlags.NONE, -1)
GLib.timeout_add_seconds(30, loop.quit)
loop.run()
