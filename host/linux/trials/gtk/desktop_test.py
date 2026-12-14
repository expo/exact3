"""Drive the GTK trial through the display and read it through AT-SPI."""
import os
from pathlib import Path
import subprocess
import sys
import time

import pyatspi as spi
from Xlib import X, display, protocol


def until(app, description, read):
    end = time.monotonic() + 10
    while time.monotonic() < end:
        if app.poll() is not None:
            raise AssertionError(f"app exited {app.returncode} before {description}")
        if value := read():
            return value
        time.sleep(0.05)
    raise AssertionError(f"did not observe {description}")


def find(root, name):
    if root.name == name:
        return root
    for child in root:
        if item := find(child, name):
            return item


def drive(app):
    connection = display.Display()
    root = connection.screen().root

    def get(name):
        return until(app, name, lambda: find(spi.Registry.getDesktop(0), name))

    def send(*args):
        subprocess.run(["xdotool", *map(str, args)], timeout=5, check=True)

    def click(widget):
        x, y, w, h = widget.queryComponent().getExtents(spi.WINDOW_COORDS)
        assert w > 0 and h > 0
        send("mousemove", x + w // 2, y + h // 2, "click", 1)

    get("Saved:  (0)")
    window = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--all", "--pid", str(app.pid),
         "--name", "^Exact$"], timeout=5, text=True
    ).strip()
    send("windowfocus", "--sync", window)

    # The Xvfb window is at the origin. Read the form's left padding.
    def background(rgb):
        def shown():
            return root.get_image(12, 128, 1, 1, X.ZPixmap, 0xFFFFFF).data[:3] == rgb

        until(app, f"displayed colour {rgb.hex()}", shown)

    background(bytes.fromhex("e1e1e1"))
    field = get("Project name")
    assert not get("Unavailable").getState().contains(spi.STATE_SENSITIVE)
    click(get("Unavailable"))
    click(field)
    send("type", "--delay", 1, "Exp")
    get("Draft: Exp")
    send("key", "Home", "Right", "Delete", "x", "End", "o")
    get("Draft: Expo")
    send("key", "ctrl+a", "ctrl+c", "End", "ctrl+v")
    get("Draft: ExpoExpo")
    send("key", "ctrl+a", "ctrl+v")
    get("Draft: Expo")
    send("key", "Tab", "Return")
    get("Saved: Expo (1)")
    background(bytes.fromhex("99cc99"))
    width = field.queryComponent().getExtents(spi.WINDOW_COORDS)[2]
    send("windowsize", window, 740, 540)
    until(app, "wider field", lambda: field.queryComponent().getExtents(spi.WINDOW_COORDS)[2] > width)
    click(get("Clear"))
    get("Draft: ")
    until(app, "editor cleared", lambda: field.queryText().characterCount == 0)
    click(get("Save"))
    get("Saved:  (2)")

    # Use the same close request a window manager sends, including when
    # the worker is waiting for GTK to finish painting.
    target = connection.create_resource_object("window", int(window))
    target.send_event(protocol.event.ClientMessage(
        window=target, client_type=connection.intern_atom("WM_PROTOCOLS"),
        data=(32, [connection.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0])
    ))
    connection.flush()
    assert app.wait(timeout=5) == 0


if __name__ == "__main__":
    fixture = Path(__file__).with_name("form.contract")
    with subprocess.Popen([sys.argv[1], fixture], env=dict(os.environ, GDK_BACKEND="x11", GSK_RENDERER="cairo")) as app:
        try:
            drive(app)
        finally:
            app.terminate()
            app.wait(timeout=5)
