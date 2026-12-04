# stayawake

Keeps an X session's screen awake while applications ask it to.

Video players and browsers ask the desktop not to blank the screen through the
`org.freedesktop.ScreenSaver` D-Bus interface. Full desktops provide it; a bare window manager
such as i3 does not, so the requests go unanswered and the screen blanks mid-video. `stayawake`
provides the interface and, while any application holds an inhibition, suspends the X server's
screensaver and DPMS timers. Inhibitions are dropped when the application releases them or exits,
and the X server lifts the suspension if `stayawake` itself exits.

## Use

```sh
cargo install --path .
```

Then start it with the session, before other applications, for example in the i3 config:

```
exec --no-startup-id ~/.cargo/bin/stayawake
```
