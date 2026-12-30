# Shows the text in the first argument with all of it selected, so Parrot can
# copy it. Prints "ready" once the window is up. The Linux version of
# text-window.swift.
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk  # noqa: E402

view = Gtk.TextView(wrap_mode=Gtk.WrapMode.WORD)
buffer = view.get_buffer()
buffer.set_text(sys.argv[1])
buffer.select_range(buffer.get_start_iter(), buffer.get_end_iter())

window = Gtk.Window(title="Text for Parrot to read")
window.set_default_size(560, 200)
window.add(view)
window.connect("map-event", lambda *_: print("ready", flush=True))
window.show_all()
Gtk.main()
